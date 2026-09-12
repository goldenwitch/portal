[CmdletBinding()]
param(
	[Parameter(Mandatory)]
	[string]$DiskSerial,
	[Parameter(Mandatory)]
	[string]$ImagePath,
	[Parameter(Mandatory)]
	[ValidatePattern('^[0-9a-fA-F]{64}$')]
	[string]$ExpectedSha256,
	[string]$Distribution = 'Ubuntu'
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

function Get-ImagePrefixHash {
	param(
		[Parameter(Mandatory)]
		[string]$Distribution,
		[Parameter(Mandatory)]
		[string]$DevicePath,
		[Parameter(Mandatory)]
		[long]$ByteCount
	)

	Assert-WslDevicePath -DevicePath $DevicePath
	if ($ByteCount -le 0) { throw 'Image byte count must be positive.' }
	$hashCommand = "set -euo pipefail; /usr/bin/dd if=$DevicePath bs=4M iflag=count_bytes count=$ByteCount status=none | /usr/bin/sha256sum"
	$hashOutput = @(wsl -d $Distribution -u root -- /bin/bash --noprofile --norc -c $hashCommand)
	if ($LASTEXITCODE -ne 0) { throw 'Image readback verification failed.' }
	$hash = (($hashOutput -join "`n").Trim() -split '\s+')[0]
	if ($hash -notmatch '^[0-9a-fA-F]{64}$') {
		throw "Image readback returned an invalid SHA-256 value: '$hash'."
	}

	return $hash
}

function Get-WslDevices {
	param(
		[Parameter(Mandatory)]
		[string]$Distribution
	)

	$json = @(wsl -d $Distribution -u root -- /usr/bin/lsblk -b -J -o PATH,PKNAME,MODEL,SERIAL,SIZE,TYPE,RO,MOUNTPOINTS)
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
		[string]$Model,
		[string[]]$AllowedPaths
	)

	$serialMatches = @($Devices | Where-Object {
		$_.type -eq 'disk' -and "$($_.serial)".Trim() -eq $Serial
	})
	if ($serialMatches.Count -gt 1) { throw "Multiple WSL disks matched serial '$Serial'." }
	if ($serialMatches.Count -eq 1) {
		$serialRecord = $serialMatches[0]
		$normalizedModel = ([string]$Model -replace '[^a-zA-Z0-9]', '').ToLowerInvariant()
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

	$normalizedModel = ([string]$Model -replace '[^a-zA-Z0-9]', '').ToLowerInvariant()
	$modelMatches = @($sizeMatches | Where-Object {
		$candidateModel = ([string]$_.model -replace '[^a-zA-Z0-9]', '').ToLowerInvariant()
		$normalizedModel.Length -gt 0 -and $candidateModel.Length -gt 0 -and
		($candidateModel.Contains($normalizedModel) -or $normalizedModel.Contains($candidateModel))
	})
	if ($modelMatches.Count -eq 1) { return $modelMatches[0] }
	if ($sizeMatches.Count -gt 1) {
		throw "Could not uniquely identify the WSL disk with size $Size bytes and model '$Model'."
	}
	if ($sizeMatches.Count -eq 1) {
		throw "WSL exposed a disk with the target size, but its model did not match '$Model'; refusing raw write."
	}

	return $null
}

function Remove-WindowsAccessPaths {
	param(
		[Parameter(Mandatory)]
		[int]$DiskNumber
	)

	$partitions = @(Get-Partition -DiskNumber $DiskNumber -ErrorAction SilentlyContinue)
	if ($partitions.Count -eq 0) { return }
	foreach ($partition in $partitions) {
		$accessPaths = @($partition.AccessPaths | Where-Object { "$($_)" -match '^[A-Za-z]:\\$' })
		foreach ($accessPath in $accessPaths) {
			Remove-PartitionAccessPath -DiskNumber $DiskNumber -PartitionNumber $partition.PartitionNumber -AccessPath "$accessPath" -ErrorAction Stop
		}
	}
}

function Test-WslDiskMounted {
	param(
		[Parameter(Mandatory)]
		[object[]]$Devices,
		[Parameter(Mandatory)]
		[string]$DiskPath
	)

	Assert-WslDevicePath -DevicePath $DiskPath
	$diskName = Split-Path -Leaf $DiskPath
	$mountedDevices = @($Devices | Where-Object {
		$isTarget = $_.path -eq $DiskPath -or "$($_.pkname)" -eq $diskName
		$mountpoints = @($_.mountpoints | Where-Object { "$($_)".Trim().Length -gt 0 })
		$isTarget -and $mountpoints.Count -gt 0
	})

	return $mountedDevices.Count -gt 0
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

$physicalDisk = "\\.\PhysicalDrive$($disk[0].Number)"
$diskSize = [int64]$disk[0].Size
$diskModel = "$($disk[0].FriendlyName)"
$driveLetter = $image.FullName.Substring(0, 1).ToLowerInvariant()
$relativePath = $image.FullName.Substring(3).Replace('\', '/')
$wslImagePath = "/mnt/$driveLetter/$relativePath"
$unmountNeeded = $false
$linuxDisk = $null
$completed = $false

try {
	$devices = Get-WslDevices -Distribution $Distribution
	$linuxDiskRecord = Get-WslDiskRecord -Devices $devices -Serial $serial -Size $diskSize -Model $diskModel
	if ($linuxDiskRecord) {
		$unmountNeeded = $true
		wsl --unmount $physicalDisk | Out-Null
		if ($LASTEXITCODE -ne 0) { throw 'Could not detach the existing WSL disk attachment.' }
		$unmountNeeded = $false
		$linuxDiskRecord = $null
		$devices = Get-WslDevices -Distribution $Distribution
	}

	$pathsBeforeMount = @($devices | Where-Object { $_.type -eq 'disk' } | ForEach-Object { "$($_.path)" })
	Remove-WindowsAccessPaths -DiskNumber $disk[0].Number
	Set-Disk -Number $disk[0].Number -IsReadOnly $false
	Set-Disk -Number $disk[0].Number -IsOffline $true
	wsl --mount $physicalDisk --bare
	if ($LASTEXITCODE -ne 0) { throw 'WSL mount failed.' }
	$unmountNeeded = $true

	$devices = Get-WslDevices -Distribution $Distribution
	$newPaths = @($devices | Where-Object {
		$_.type -eq 'disk' -and $pathsBeforeMount -notcontains "$($_.path)"
	} | ForEach-Object { "$($_.path)" })
	$linuxDiskRecord = Get-WslDiskRecord -Devices $devices -Serial $serial -Size $diskSize -Model $diskModel -AllowedPaths $newPaths
	if (-not $linuxDiskRecord) { throw 'WSL mounted the disk but did not expose it to the selected distribution.' }

	$linuxDisk = $linuxDiskRecord.path
	if (Test-WslDiskMounted -Devices $devices -DiskPath $linuxDisk) {
		throw "The WSL disk '$linuxDisk' has mounted child devices; refusing raw image write."
	}

	$readbackHash = Get-ImagePrefixHash -Distribution $Distribution -DevicePath $linuxDisk -ByteCount $image.Length
	if ($readbackHash -ieq $sourceHash) {
		Write-Output "USB already contains the image prefix with SHA-256 $sourceHash; skipping write."
	} else {
		wsl -d $Distribution -u root -- /usr/bin/dd "if=$wslImagePath" "of=$linuxDisk" bs=4M status=progress conv=fsync
		if ($LASTEXITCODE -ne 0) { throw 'Image write failed.' }
		$flushCommand = "set -euo pipefail; /usr/bin/sync; /usr/sbin/blockdev --flushbufs $linuxDisk"
		wsl -d $Distribution -u root -- /bin/bash --noprofile --norc -c $flushCommand
		if ($LASTEXITCODE -ne 0) { throw 'Image flush failed.' }

		$readbackHash = Get-ImagePrefixHash -Distribution $Distribution -DevicePath $linuxDisk -ByteCount $image.Length
	}

	if ($readbackHash -ine $sourceHash) {
		throw "Image readback hash mismatch. Source: $sourceHash; USB image prefix: $readbackHash."
	}
	$completed = $true
}
finally {
	$unmountFailed = $false
	if ($unmountNeeded) {
		wsl --unmount $physicalDisk | Out-Null
		$unmountFailed = $LASTEXITCODE -ne 0
	}

	if ($unmountFailed) {
		Set-Disk -Number $disk[0].Number -IsReadOnly $true
		Set-Disk -Number $disk[0].Number -IsOffline $true
		throw 'Could not unmount the WSL disk; the disk was left offline.'
	}

	Set-Disk -Number $disk[0].Number -IsReadOnly $true
	Set-Disk -Number $disk[0].Number -IsOffline $true
	if ($completed) {
		Write-Output 'USB verified and left read-only and offline; Windows automount remains disabled to protect the image.'
	}
}