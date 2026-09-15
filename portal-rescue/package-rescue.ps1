[CmdletBinding()]
param(
	[Parameter(Mandatory)]
	[string]$KernelPath,
	[Parameter(Mandatory)]
	[string]$InitramfsPath,
	[Parameter(Mandatory)]
	[string]$GrubEfiPath,
	[Parameter(Mandatory)]
	[string]$PortalBinaryPath,
	[Parameter(Mandatory)]
	[string]$SupervisorBinaryPath,
	[Parameter(Mandatory)]
	[string]$OutputDirectory
)

$ErrorActionPreference = 'Stop'

function Get-RequiredFile {
	param([Parameter(Mandatory)][string]$Path)

	$file = Get-Item -LiteralPath $Path -ErrorAction Stop
	if ($file.PSIsContainer) {
		throw "Expected a file, got a directory: '$($file.FullName)'."
	}
	return $file
}

$kernel = Get-RequiredFile -Path $KernelPath
$initramfs = Get-RequiredFile -Path $InitramfsPath
$grubEfi = Get-RequiredFile -Path $GrubEfiPath
$portalBinary = Get-RequiredFile -Path $PortalBinaryPath
$supervisorBinary = Get-RequiredFile -Path $SupervisorBinaryPath
$grubConfig = Get-RequiredFile -Path (Join-Path $PSScriptRoot 'boot\grub.cfg')

$output = [System.IO.Path]::GetFullPath($OutputDirectory)
if (Test-Path -LiteralPath $output) {
	throw "Output directory already exists: '$output'."
}

$efiBoot = Join-Path $output 'EFI\BOOT'
$bootGrub = Join-Path $output 'boot\grub'
$portalDirectory = Join-Path $output 'portal'
New-Item -ItemType Directory -Path $efiBoot, $bootGrub, $portalDirectory | Out-Null

Copy-Item -LiteralPath $grubEfi.FullName -Destination (Join-Path $efiBoot 'BOOTX64.EFI')
Copy-Item -LiteralPath $grubConfig.FullName -Destination (Join-Path $bootGrub 'grub.cfg')
Copy-Item -LiteralPath $kernel.FullName -Destination (Join-Path $output 'boot\vmlinuz')
Copy-Item -LiteralPath $initramfs.FullName -Destination (Join-Path $output 'boot\initramfs')
Copy-Item -LiteralPath $portalBinary.FullName -Destination (Join-Path $portalDirectory 'portal-rescue')
Copy-Item -LiteralPath $supervisorBinary.FullName -Destination (Join-Path $portalDirectory 'portal-rescue-supervisor')

$files = @(
	[ordered]@{ path = 'EFI/BOOT/BOOTX64.EFI'; source = $grubEfi.FullName },
	[ordered]@{ path = 'boot/grub/grub.cfg'; source = $grubConfig.FullName },
	[ordered]@{ path = 'boot/vmlinuz'; source = $kernel.FullName },
	[ordered]@{ path = 'boot/initramfs'; source = $initramfs.FullName },
	[ordered]@{ path = 'portal/portal-rescue'; source = $portalBinary.FullName },
	[ordered]@{ path = 'portal/portal-rescue-supervisor'; source = $supervisorBinary.FullName }
)
$manifest = [ordered]@{
	format = 'portal-rescue-tree-v1'
	boardEndpoints = 16
	files = @($files | ForEach-Object {
		[ordered]@{
			path = $_.path
			sha256 = (Get-FileHash -LiteralPath (Join-Path $output $_.path.Replace('/', '\')) -Algorithm SHA256).Hash.ToLowerInvariant()
		}
	})
}
$manifest | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $output 'manifest.json') -Encoding utf8

Write-Output "Portal rescue tree created: $output"