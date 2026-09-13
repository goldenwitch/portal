[CmdletBinding(SupportsShouldProcess = $true, ConfirmImpact = 'High')]
param(
	[Parameter(Mandatory)]
	[string]$DiskSerial,
	[Parameter(Mandatory)]
	[string]$ImagePath,
	[Parameter(Mandatory)]
	[ValidatePattern('^[0-9a-fA-F]{64}$')]
	[string]$ExpectedSha256,
	[switch]$WriteImage
)

$ErrorActionPreference = 'Stop'

function Assert-Administrator {
	$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
	$principal = [Security.Principal.WindowsPrincipal]::new($identity)
	if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
		throw 'Run the physical USB operation from an elevated PowerShell session.'
	}
}

function Get-RequiredImage {
	$image = Get-Item -LiteralPath $ImagePath -ErrorAction Stop
	if ($image.PSIsContainer) {
		throw "ImagePath must identify a file: '$($image.FullName)'."
	}
	return $image
}

function Get-TargetDisk {
	$serial = $DiskSerial.Trim()
	if ([string]::IsNullOrWhiteSpace($serial)) {
		throw 'DiskSerial must not be empty.'
	}
	$matches = @(Get-Disk | Where-Object {
		$_.BusType -eq 'USB' -and "$($_.SerialNumber)".Trim() -eq $serial
	})
	if ($matches.Count -ne 1) {
		throw "Expected one USB disk with serial '$serial'; found $($matches.Count)."
	}
	$disk = $matches[0]
	if ($disk.IsBoot -or $disk.IsSystem) {
		throw "Refusing boot or system disk $($disk.Number) ('$($disk.FriendlyName)')."
	}
	return $disk
}

function Remove-DiskAccessPaths {
	param([Parameter(Mandatory)][int]$DiskNumber)

	$partitions = @(Get-Partition -DiskNumber $DiskNumber -ErrorAction SilentlyContinue)
	foreach ($partition in $partitions) {
		$accessPaths = @($partition.AccessPaths | Where-Object { "$($_)" -match '^[A-Za-z]:\\$' })
		foreach ($accessPath in $accessPaths) {
			Remove-PartitionAccessPath `
				-DiskNumber $DiskNumber `
				-PartitionNumber $partition.PartitionNumber `
				-AccessPath "$accessPath" `
				-ErrorAction Stop
		}
	}
}

function Set-ReadOnlyAndVerify {
	param([Parameter(Mandatory)][int]$DiskNumber)

	Set-Disk -Number $DiskNumber -IsReadOnly $true -ErrorAction Stop
	$state = Get-Disk -Number $DiskNumber -ErrorAction Stop
	if (-not $state.IsReadOnly) {
		throw "Disk $DiskNumber did not report read-only after Set-Disk."
	}
}

function Get-DeviceHash {
	param(
		[Parameter(Mandatory)][System.IO.Stream]$Stream,
		[Parameter(Mandatory)][long]$Length
	)

	$hasher = [System.Security.Cryptography.IncrementalHash]::CreateHash(
		[System.Security.Cryptography.HashAlgorithmName]::SHA256
	)
	$buffer = [byte[]]::new(1024 * 1024)
	$remaining = $Length
	try {
		while ($remaining -gt 0) {
			$count = [int][Math]::Min($buffer.Length, $remaining)
			$read = $Stream.Read($buffer, 0, $count)
			if ($read -ne $count) {
				throw "Device ended after $($Length - $remaining) bytes; expected $Length bytes."
			}
			$hasher.AppendData($buffer, 0, $read)
			$remaining -= $read
		}
		return [Convert]::ToHexString($hasher.GetHashAndReset()).ToLowerInvariant()
	}
	finally {
		$hasher.Dispose()
	}
}

$image = Get-RequiredImage
$sourceHash = (Get-FileHash -LiteralPath $image.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
if ($sourceHash -ne $ExpectedSha256.ToLowerInvariant()) {
	throw "Image SHA-256 mismatch. Actual: $sourceHash; Expected: $ExpectedSha256."
}

$disk = Get-TargetDisk
if ([int64]$image.Length -gt [int64]$disk.Size) {
	throw "Image is $($image.Length) bytes, larger than USB disk $($disk.Size) bytes."
}

Write-Output 'portal_usb_preflight=ok'
Write-Output "image=$($image.FullName)"
Write-Output "image_bytes=$($image.Length)"
Write-Output "image_sha256=$sourceHash"
Write-Output "disk_number=$($disk.Number)"
Write-Output "disk_serial=$($disk.SerialNumber)"
Write-Output "disk_model=$($disk.FriendlyName)"
Write-Output "disk_bytes=$($disk.Size)"

if (-not $WriteImage) {
	Write-Output 'portal_usb_write=not-requested'
	return
}

Assert-Administrator
$physicalPath = "\\.\PhysicalDrive$($disk.Number)"
$confirmation = "WRITE PORTAL USB $($disk.Number) $($disk.SerialNumber)"
if (-not $PSCmdlet.ShouldProcess($physicalPath, 'write and verify Portal rescue image')) {
	return
}
$typedConfirmation = Read-Host "Type '$confirmation' to continue"
if ($typedConfirmation -cne $confirmation) {
	throw 'Confirmation did not match; no USB write was attempted.'
}

$offline = $false
$source = $null
$target = $null
$completed = $false
$readonlyVerified = $false
$cleanupErrors = @()
try {
	Remove-DiskAccessPaths -DiskNumber $disk.Number
	Set-Disk -Number $disk.Number -IsReadOnly $false
	Set-Disk -Number $disk.Number -IsOffline $true
	$offline = $true

	$source = [System.IO.FileStream]::new(
		$image.FullName,
		[System.IO.FileMode]::Open,
		[System.IO.FileAccess]::Read,
		[System.IO.FileShare]::Read,
		1024 * 1024,
		[System.IO.FileOptions]::SequentialScan
	)
	$target = [System.IO.FileStream]::new(
		$physicalPath,
		[System.IO.FileMode]::Open,
		[System.IO.FileAccess]::ReadWrite,
		[System.IO.FileShare]::ReadWrite,
		1024 * 1024,
		[System.IO.FileOptions]::WriteThrough
	)
	$buffer = [byte[]]::new(1024 * 1024)
	while (($read = $source.Read($buffer, 0, $buffer.Length)) -gt 0) {
		$target.Write($buffer, 0, $read)
	}
	$target.Flush($true)
	$target.Position = 0
	$verifiedHash = Get-DeviceHash -Stream $target -Length $image.Length
	if ($verifiedHash -ne $sourceHash) {
		throw "USB verification hash mismatch. Image: $sourceHash; USB: $verifiedHash."
	}
	$completed = $true
}
finally {
	if ($target) { $target.Dispose() }
	if ($source) { $source.Dispose() }
	try {
		Set-ReadOnlyAndVerify -DiskNumber $disk.Number
		$readonlyVerified = $true
		Write-Output 'portal_usb_readonly=verified'
	}
	catch {
		$cleanupErrors += "read-only protection failed: $($_.Exception.Message)"
	}
	if ($offline) {
		try { Set-Disk -Number $disk.Number -IsOffline $false -ErrorAction Stop } catch {
			$cleanupErrors += "bringing USB online failed: $($_.Exception.Message)"
		}
	}
	if ($cleanupErrors.Count -gt 0) {
		throw ($cleanupErrors -join '; ')
	}
}

if (-not $completed) {
	throw 'USB write did not complete verification.'
}
if (-not $readonlyVerified) {
	throw 'USB write completed without verified read-only protection.'
}
Write-Output 'portal_usb_write=ok'
Write-Output "verified_sha256=$sourceHash"