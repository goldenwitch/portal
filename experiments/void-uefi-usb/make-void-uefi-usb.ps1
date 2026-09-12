[CmdletBinding()]
param(
	[Parameter(Mandatory)]
	[string]$DiskSerial,
	[Parameter(Mandatory)]
	[string]$ImagePath,
	[Parameter(Mandatory)]
	[ValidatePattern('^[0-9a-fA-F]{64}$')]
	[string]$ExpectedSha256,
	[string]$Distribution = 'Ubuntu',
	[string]$GrubConfigPath = '',
	[string]$UserspaceScriptPath = '',
	[string]$DiagnosticsScriptPath = '',
	[string]$BootstrapScriptPath = '',
	[string]$OnboardInstallerScriptPath = ''
)

$ErrorActionPreference = 'Stop'

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = [Security.Principal.WindowsPrincipal]::new($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
	throw 'Run this script from an elevated PowerShell session.'
}

$serial = $DiskSerial.Trim()
if ([string]::IsNullOrWhiteSpace($serial)) { throw 'DiskSerial must not be empty.' }

$image = Get-Item -LiteralPath $ImagePath
if ($image.PSIsContainer) { throw "ImagePath must identify a file: '$($image.FullName)'." }
if ($image.FullName -notmatch '^[A-Za-z]:\\') { throw 'ImagePath must be on a local drive accessible through /mnt.' }

if ([string]::IsNullOrWhiteSpace($GrubConfigPath)) {
	$GrubConfigPath = Join-Path $PSScriptRoot 'void-uefi-grub.cfg'
}
$grubConfig = Get-Item -LiteralPath $GrubConfigPath
if ($grubConfig.PSIsContainer) { throw "GrubConfigPath must identify a file: '$($grubConfig.FullName)'." }

if ([string]::IsNullOrWhiteSpace($UserspaceScriptPath)) {
	$UserspaceScriptPath = Join-Path $PSScriptRoot 'void-userspace-setup.sh'
}
$userspaceScript = Get-Item -LiteralPath $UserspaceScriptPath
if ($userspaceScript.PSIsContainer) { throw "UserspaceScriptPath must identify a file: '$($userspaceScript.FullName)'." }

if ([string]::IsNullOrWhiteSpace($DiagnosticsScriptPath)) {
	$DiagnosticsScriptPath = Join-Path $PSScriptRoot 'void-diagnostics.sh'
}
$diagnosticsScript = Get-Item -LiteralPath $DiagnosticsScriptPath
if ($diagnosticsScript.PSIsContainer) { throw "DiagnosticsScriptPath must identify a file: '$($diagnosticsScript.FullName)'." }

if ([string]::IsNullOrWhiteSpace($BootstrapScriptPath)) {
	$BootstrapScriptPath = Join-Path $PSScriptRoot 'void-bootstrap.sh'
}
$bootstrapScript = Get-Item -LiteralPath $BootstrapScriptPath
if ($bootstrapScript.PSIsContainer) { throw "BootstrapScriptPath must identify a file: '$($bootstrapScript.FullName)'." }

if ([string]::IsNullOrWhiteSpace($OnboardInstallerScriptPath)) {
	$OnboardInstallerScriptPath = Join-Path $PSScriptRoot 'void-install-onboard.sh'
}
$onboardInstallerScript = Get-Item -LiteralPath $OnboardInstallerScriptPath
if ($onboardInstallerScript.PSIsContainer) { throw "OnboardInstallerScriptPath must identify a file: '$($onboardInstallerScript.FullName)'." }

$sourceHash = (Get-FileHash -LiteralPath $image.FullName -Algorithm SHA256).Hash
if ($sourceHash -ine $ExpectedSha256) {
	throw "Source SHA-256 does not match ExpectedSha256. Source: $sourceHash; Expected: $ExpectedSha256."
}

& mountvol /N | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'Could not disable Windows automount.' }
$mountManager = Get-ItemProperty -Path 'HKLM:\SYSTEM\CurrentControlSet\Services\mountmgr' -ErrorAction Stop
if ($mountManager.NoAutoMount -ne 1) { throw 'Windows automount is still enabled.' }

function Assert-WslDevicePath {
	param(
		[Parameter(Mandatory)]
		[string]$DevicePath
	)

	if ($DevicePath -notmatch '^/dev/[A-Za-z0-9._-]+$') {
		throw "Refusing unexpected WSL device path '$DevicePath'."
	}
}

function ConvertTo-WslPath {
	param(
		[Parameter(Mandatory)]
		[string]$WindowsPath
	)

	$fullPath = (Get-Item -LiteralPath $WindowsPath).FullName
	if ($fullPath -notmatch '^[A-Za-z]:\\') { throw "Path must be on a local drive accessible through /mnt: '$fullPath'." }
	$driveLetter = $fullPath.Substring(0, 1).ToLowerInvariant()
	$relativePath = $fullPath.Substring(3).Replace('\', '/')
	return "/mnt/$driveLetter/$relativePath"
}

function Get-WslDevices {
	$json = @(wsl -d $Distribution -u root -- /usr/bin/lsblk -b -J -o PATH,PKNAME,MODEL,SERIAL,SIZE,TYPE)
	if ($LASTEXITCODE -ne 0) { throw 'Could not inspect WSL block devices.' }
	return (($json -join "`n") | ConvertFrom-Json).blockdevices
}

function Get-WslDiskRecord {
	param(
		[Parameter(Mandatory)]
		[object[]]$Devices,
		[Parameter(Mandatory)]
		[string]$Serial,
		[Parameter(Mandatory)]
		[long]$Size,
		[Parameter(Mandatory)]
		[string]$Model,
		[string[]]$AllowedPaths
	)

	$serialMatches = @($Devices | Where-Object {
		$_.type -eq 'disk' -and "$($_.serial)".Trim() -eq $Serial
	})
	if ($serialMatches.Count -gt 1) { throw "Multiple WSL disks matched serial '$Serial'." }
	if ($serialMatches.Count -eq 1) {
		$serialRecord = $serialMatches[0]
		$normalizedModel = ($Model -replace '[^a-zA-Z0-9]', '').ToLowerInvariant()
		$candidateModel = ([string]$serialRecord.model -replace '[^a-zA-Z0-9]', '').ToLowerInvariant()
		if ([int64]$serialRecord.size -ne $Size) {
			throw "WSL disk with serial '$Serial' has size $($serialRecord.size), expected $Size."
		}
		if ($normalizedModel.Length -gt 0 -and $candidateModel.Length -gt 0 -and
			-not ($candidateModel.Contains($normalizedModel) -or $normalizedModel.Contains($candidateModel))) {
			throw "WSL disk with serial '$Serial' has model '$($serialRecord.model)', expected '$Model'."
		}
		if ($AllowedPaths -and $AllowedPaths -notcontains "$($serialRecord.path)") { return $null }
		return $serialRecord
	}

	$sizeMatches = @($Devices | Where-Object {
		$_.type -eq 'disk' -and [int64]$_.size -eq $Size
	})
	if ($AllowedPaths) {
		$sizeMatches = @($sizeMatches | Where-Object { $AllowedPaths -contains "$($_.path)" })
	}
	$normalizedModel = ($Model -replace '[^a-zA-Z0-9]', '').ToLowerInvariant()
	$modelMatches = @($sizeMatches | Where-Object {
		$candidateModel = ([string]$_.model -replace '[^a-zA-Z0-9]', '').ToLowerInvariant()
		$candidateModel.Length -gt 0 -and
		$normalizedModel.Length -gt 0 -and
		($candidateModel.Contains($normalizedModel) -or $normalizedModel.Contains($candidateModel))
	})
	if ($modelMatches.Count -eq 1) { return $modelMatches[0] }
	if ($sizeMatches.Count -gt 1) { throw "Could not uniquely identify the WSL disk with size $Size bytes and model '$Model'." }
	if ($sizeMatches.Count -eq 1) { throw "WSL exposed a disk with the target size, but its model did not match '$Model'." }
	return $null
}

function Remove-WindowsAccessPaths {
	param([Parameter(Mandatory)][int]$DiskNumber)

	$partitions = @(Get-Partition -DiskNumber $DiskNumber -ErrorAction SilentlyContinue)
	if ($partitions.Count -eq 0) { return }
	foreach ($partition in $partitions) {
		$accessPaths = @($partition.AccessPaths | Where-Object { "$($_)" -match '^[A-Za-z]:\\$' })
		foreach ($accessPath in $accessPaths) {
			Remove-PartitionAccessPath -DiskNumber $DiskNumber -PartitionNumber $partition.PartitionNumber -AccessPath "$accessPath" -ErrorAction Stop
		}
	}
}

function Get-WslPartitionPath {
	param(
		[Parameter(Mandatory)]
		[string]$DiskPath,
		[Parameter(Mandatory)]
		[int]$PartitionNumber
	)

	Assert-WslDevicePath -DevicePath $DiskPath
	if ($DiskPath -match '/dev/(nvme\d+n\d+|mmcblk\d+|loop\d+)$') {
		return "${DiskPath}p$PartitionNumber"
	}
	return "${DiskPath}$PartitionNumber"
}

function Assert-WslCommand {
	param(
		[Parameter(Mandatory)]
		[string]$Name,
		[string[]]$Arguments = @()
	)

	wsl -d $Distribution -u root -- $Name @Arguments
	if ($LASTEXITCODE -ne 0) { throw "WSL command failed: $Name $($Arguments -join ' ')" }
}

$disk = @(Get-Disk | Where-Object {
	$_.BusType -eq 'USB' -and "$($_.SerialNumber)".Trim() -eq $serial
})
if ($disk.Count -ne 1) {
	throw "Expected one USB disk with serial '$serial'; found $($disk.Count)."
}
if ([int64]$image.Length -gt [int64]$disk[0].Size) {
	throw "Image is $($image.Length) bytes, larger than target disk size $($disk[0].Size) bytes."
}

$diskNumber = [int]$disk[0].Number
$physicalDisk = "\\.\PhysicalDrive$diskNumber"
$diskSize = [int64]$disk[0].Size
$diskModel = "$($disk[0].FriendlyName)"
$wslImagePath = ConvertTo-WslPath -WindowsPath $image.FullName
$wslUserspaceScriptPath = ConvertTo-WslPath -WindowsPath $userspaceScript.FullName
$wslDiagnosticsScriptPath = ConvertTo-WslPath -WindowsPath $diagnosticsScript.FullName
$wslBootstrapScriptPath = ConvertTo-WslPath -WindowsPath $bootstrapScript.FullName
$wslOnboardInstallerScriptPath = ConvertTo-WslPath -WindowsPath $onboardInstallerScript.FullName
$attached = $false
$espMounted = $false
$dataMounted = $false
$sourceMounted = $false
$completed = $false
$espMountPath = '/tmp/void-uefi-esp'
$dataMountPath = '/tmp/void-uefi-data'
$sourceMountPath = '/tmp/void-uefi-source'
$standaloneGrubPath = '/tmp/void-uefi-BOOTX64.EFI'

try {
	$devices = Get-WslDevices
	$existing = Get-WslDiskRecord -Devices $devices -Serial $serial -Size $diskSize -Model $diskModel
	if ($existing) {
		wsl --unmount $physicalDisk | Out-Null
		if ($LASTEXITCODE -ne 0) { throw 'Could not detach the existing WSL disk attachment.' }
		$devices = Get-WslDevices
	}

	$pathsBeforeMount = @($devices | Where-Object { $_.type -eq 'disk' } | ForEach-Object { "$($_.path)" })
	Remove-WindowsAccessPaths -DiskNumber $diskNumber
	Set-Disk -Number $diskNumber -IsReadOnly $false
	Set-Disk -Number $diskNumber -IsOffline $true
	wsl --mount $physicalDisk --bare
	if ($LASTEXITCODE -ne 0) { throw 'WSL mount failed.' }
	$attached = $true

	$devices = Get-WslDevices
	$newPaths = @($devices | Where-Object {
		$_.type -eq 'disk' -and $pathsBeforeMount -notcontains "$($_.path)"
	} | ForEach-Object { "$($_.path)" })
	$record = Get-WslDiskRecord -Devices $devices -Serial $serial -Size $diskSize -Model $diskModel -AllowedPaths $newPaths
	if (-not $record) { throw 'WSL mounted the disk but did not expose the target USB.' }

	$linuxDisk = "$($record.path)"
	Assert-WslCommand -Name '/bin/mkdir' -Arguments @('-p', $sourceMountPath)
	wsl -d $Distribution -u root -- /bin/mount -o loop,ro $wslImagePath $sourceMountPath
	if ($LASTEXITCODE -ne 0) { throw 'Could not mount the source Void ISO for contract validation.' }
	$sourceMounted = $true
	$sourceLabel = (@(wsl -d $Distribution -u root -- /usr/sbin/blkid -p -s LABEL -o value $wslImagePath) -join '').Trim()
	if ($LASTEXITCODE -ne 0 -or $sourceLabel -ne 'VOID_LIVE') {
		throw "Source image label is '$sourceLabel', expected 'VOID_LIVE'."
	}
	Assert-WslCommand -Name '/usr/bin/test' -Arguments @('-f', "$sourceMountPath/boot/vmlinuz")
	Assert-WslCommand -Name '/usr/bin/test' -Arguments @('-f', "$sourceMountPath/boot/initrd")
	$espPath = Get-WslPartitionPath -DiskPath $linuxDisk -PartitionNumber 1
	$livePath = Get-WslPartitionPath -DiskPath $linuxDisk -PartitionNumber 2
	$dataPath = Get-WslPartitionPath -DiskPath $linuxDisk -PartitionNumber 3
	$sectorOutput = @(wsl -d $Distribution -u root -- /usr/sbin/blockdev --getsz $linuxDisk)
	if ($LASTEXITCODE -ne 0) { throw 'Could not read USB sector count.' }
	$diskSectors = [int64](($sectorOutput -join '').Trim())
	$imageSectors = [int64][math]::Ceiling($image.Length / 512)
	$espStart = [int64]2048
	$espSectors = [int64]524288
	$liveStart = $espStart + $espSectors
	$liveEnd = $liveStart + $imageSectors - 1
	$dataStart = [int64]([math]::Ceiling(($liveEnd + 1) / 2048) * 2048)
	if ($dataStart -ge ($diskSectors - 2048)) { throw 'USB is too small for the EFI, Void, and data partitions.' }

	$partitionArguments = @(
		'--clear',
		"--new=1:${espStart}:$($liveStart - 1)",
		'--typecode=1:EF00',
		'--change-name=1:VOID_EFI',
		"--new=2:${liveStart}:$liveEnd",
		'--typecode=2:0700',
		'--change-name=2:VOID_LIVE',
		"--new=3:${dataStart}:0",
		'--typecode=3:8300',
		'--change-name=3:VOID_DATA',
		$linuxDisk
	)
	wsl -d $Distribution -u root -- /usr/sbin/sgdisk @partitionArguments
	if ($LASTEXITCODE -ne 0) { throw 'Could not create the adapter partition table.' }

	Assert-WslCommand -Name '/usr/sbin/partprobe' -Arguments @($linuxDisk)
	Assert-WslCommand -Name '/usr/bin/udevadm' -Arguments @('settle', '--timeout=5')
	Assert-WslCommand -Name '/usr/sbin/mkfs.fat' -Arguments @('-F', '32', '-n', 'VOID_EFI', $espPath)
	Assert-WslCommand -Name '/usr/sbin/mkfs.ext4' -Arguments @('-F', '-L', 'VOID_DATA', $dataPath)

	$grubConfigBytes = [System.Text.Encoding]::UTF8.GetBytes((Get-Content -LiteralPath $grubConfig.FullName -Raw))
	$grubConfigBase64 = [Convert]::ToBase64String($grubConfigBytes)
	$grubBuildCommand = "set -euo pipefail; printf '%s' '$grubConfigBase64' | /usr/bin/base64 -d > /tmp/void-uefi-grub.cfg; /usr/bin/grub-mkstandalone -O x86_64-efi -o $standaloneGrubPath -d /usr/lib/grub/x86_64-efi --modules='part_gpt fat search search_fs_file linux normal configfile' 'boot/grub/grub.cfg=/tmp/void-uefi-grub.cfg'"
	wsl -d $Distribution -u root -- /bin/bash --noprofile --norc -c $grubBuildCommand
	if ($LASTEXITCODE -ne 0) { throw 'Could not build the standalone GRUB EFI launcher.' }

	wsl -d $Distribution -u root -- /usr/bin/dd "if=$wslImagePath" "of=$livePath" bs=4M status=progress conv=fsync
	if ($LASTEXITCODE -ne 0) { throw 'Could not write the Void ISO partition.' }

	Assert-WslCommand -Name '/bin/mkdir' -Arguments @('-p', $espMountPath)
	wsl -d $Distribution -u root -- /bin/mount -t vfat $espPath $espMountPath
	if ($LASTEXITCODE -ne 0) { throw 'Could not mount the new FAT32 EFI partition.' }
	$espMounted = $true
	Assert-WslCommand -Name '/bin/mkdir' -Arguments @('-p', "$espMountPath/EFI/BOOT")
	Assert-WslCommand -Name '/bin/mkdir' -Arguments @('-p', "$espMountPath/void")
	Assert-WslCommand -Name '/bin/mkdir' -Arguments @('-p', "$espMountPath/setup")
	Assert-WslCommand -Name '/bin/cp' -Arguments @($standaloneGrubPath, "$espMountPath/EFI/BOOT/BOOTX64.EFI")
	Assert-WslCommand -Name '/bin/cp' -Arguments @("$sourceMountPath/boot/vmlinuz", "$espMountPath/void/vmlinuz")
	Assert-WslCommand -Name '/bin/cp' -Arguments @("$sourceMountPath/boot/initrd", "$espMountPath/void/initrd")
	wsl -d $Distribution -u root -- /bin/umount $sourceMountPath | Out-Null
	if ($LASTEXITCODE -ne 0) { throw 'Could not unmount the source Void ISO.' }
	$sourceMounted = $false
	Assert-WslCommand -Name '/bin/cp' -Arguments @($wslUserspaceScriptPath, "$espMountPath/setup/void-userspace-setup.sh")
	Assert-WslCommand -Name '/bin/cp' -Arguments @($wslDiagnosticsScriptPath, "$espMountPath/setup/void-diagnostics.sh")
	Assert-WslCommand -Name '/bin/cp' -Arguments @($wslBootstrapScriptPath, "$espMountPath/setup/void-bootstrap.sh")
	Assert-WslCommand -Name '/bin/cp' -Arguments @($wslOnboardInstallerScriptPath, "$espMountPath/setup/void-install-onboard.sh")
	Assert-WslCommand -Name '/bin/chmod' -Arguments @('755', "$espMountPath/setup/void-userspace-setup.sh")
	Assert-WslCommand -Name '/bin/chmod' -Arguments @('755', "$espMountPath/setup/void-diagnostics.sh")
	Assert-WslCommand -Name '/bin/chmod' -Arguments @('755', "$espMountPath/setup/void-bootstrap.sh")
	Assert-WslCommand -Name '/bin/chmod' -Arguments @('755', "$espMountPath/setup/void-install-onboard.sh")
	Assert-WslCommand -Name '/usr/bin/test' -Arguments @('-s', "$espMountPath/EFI/BOOT/BOOTX64.EFI")
	Assert-WslCommand -Name '/usr/bin/test' -Arguments @('-s', "$espMountPath/void/vmlinuz")
	Assert-WslCommand -Name '/usr/bin/test' -Arguments @('-s', "$espMountPath/void/initrd")
	Assert-WslCommand -Name '/usr/bin/test' -Arguments @('-s', "$espMountPath/setup/void-bootstrap.sh")
	Assert-WslCommand -Name '/usr/bin/test' -Arguments @('-s', "$espMountPath/setup/void-diagnostics.sh")
	Assert-WslCommand -Name '/usr/bin/test' -Arguments @('-s', "$espMountPath/setup/void-install-onboard.sh")
	Assert-WslCommand -Name '/usr/bin/test' -Arguments @('-s', "$espMountPath/setup/void-userspace-setup.sh")
	Assert-WslCommand -Name '/usr/bin/grub-file' -Arguments @('--is-x86_64-efi', "$espMountPath/EFI/BOOT/BOOTX64.EFI")
	Assert-WslCommand -Name '/usr/bin/grub-file' -Arguments @('--is-x86-linux', "$espMountPath/void/vmlinuz")
	Assert-WslCommand -Name '/bin/sync' -Arguments @()
	wsl -d $Distribution -u root -- /bin/umount $espMountPath | Out-Null
	if ($LASTEXITCODE -ne 0) { throw 'Could not unmount the new FAT32 EFI partition.' }
	$espMounted = $false

	Assert-WslCommand -Name '/bin/mkdir' -Arguments @('-p', $dataMountPath)
	wsl -d $Distribution -u root -- /bin/mount -t ext4 $dataPath $dataMountPath
	if ($LASTEXITCODE -ne 0) { throw 'Could not mount the new VOID_DATA partition.' }
	$dataMounted = $true
	wsl -d $Distribution -u root -- /bin/umount $dataMountPath | Out-Null
	if ($LASTEXITCODE -ne 0) { throw 'Could not unmount the new VOID_DATA partition.' }
	$dataMounted = $false

	$flushCommand = "set -euo pipefail; /usr/bin/sync; /usr/sbin/blockdev --flushbufs $linuxDisk"
	wsl -d $Distribution -u root -- /bin/bash --noprofile --norc -c $flushCommand
	if ($LASTEXITCODE -ne 0) { throw 'Could not flush the adapter USB.' }

	$verifyCommand = "set -o pipefail; /usr/bin/dd if=$livePath bs=4M iflag=count_bytes count=$($image.Length) status=none | /usr/bin/sha256sum"
	$verifyOutput = @(wsl -d $Distribution -u root -- /bin/bash --noprofile --norc -c $verifyCommand)
	if ($LASTEXITCODE -ne 0) { throw 'Adapter ISO partition verification failed.' }
	$verifyHash = (($verifyOutput -join "`n").Trim() -split '\s+')[0]
	if ($verifyHash -ine $sourceHash) {
		throw "Adapter ISO partition hash mismatch. Source: $sourceHash; Partition: $verifyHash."
	}
	$completed = $true
}
finally {
	$cleanupErrors = @()
	if ($sourceMounted) {
		wsl -d $Distribution -u root -- /bin/umount $sourceMountPath | Out-Null
		if ($LASTEXITCODE -ne 0) { $cleanupErrors += 'source ISO unmount failed' }
	}
	if ($dataMounted) {
		wsl -d $Distribution -u root -- /bin/umount $dataMountPath | Out-Null
		if ($LASTEXITCODE -ne 0) { $cleanupErrors += 'VOID_DATA unmount failed' }
	}
	if ($espMounted) {
		wsl -d $Distribution -u root -- /bin/umount $espMountPath | Out-Null
		if ($LASTEXITCODE -ne 0) { $cleanupErrors += 'EFI partition unmount failed' }
	}
	if ($attached) {
		wsl --unmount $physicalDisk | Out-Null
		if ($LASTEXITCODE -ne 0) { $cleanupErrors += 'WSL disk detach failed' }
	}
	try { Set-Disk -Number $diskNumber -IsReadOnly $true } catch { $cleanupErrors += "read-only failed: $($_.Exception.Message)" }
	try { Set-Disk -Number $diskNumber -IsOffline $true } catch { $cleanupErrors += "offline failed: $($_.Exception.Message)" }
	if ($cleanupErrors.Count -gt 0) {
		throw "Cleanup failed: $($cleanupErrors -join '; ')"
	}
	if ($completed) {
		Write-Output "UEFI adapter written and verified with a VOID_DATA userspace partition. ISO partition SHA-256: $sourceHash. USB left read-only and offline."
	}
}