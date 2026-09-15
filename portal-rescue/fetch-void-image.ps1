[CmdletBinding()]
param(
	[ValidateSet('base', 'xfce')]
	[string]$Flavor = 'base',
	[string]$OutputDirectory = (Join-Path ([System.IO.Path]::GetTempPath()) 'portal-void'),
	[string]$Mirror = 'https://repo-default.voidlinux.org/live/current'
)

$ErrorActionPreference = 'Stop'

$images = @{
	base = [ordered]@{
		name = 'void-live-x86_64-20250202-base.iso'
		sha256 = '0f7439f500740f62dd18972cae448cec7d8a85032c7eb8f1bf946100d9a92161'
	}
	xfce = [ordered]@{
		name = 'void-live-x86_64-20250202-xfce.iso'
		sha256 = '40ff378e6cbc74680b30eb0af0003af0abc750b2589f18d4733f9f30bcc79d5b'
	}
}

$image = $images[$Flavor]
New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null
$outputPath = Join-Path $OutputDirectory $image.name
$temporaryPath = "$outputPath.download"
$uri = "$Mirror/$($image.name)"

try {
	if (-not (Test-Path -LiteralPath $outputPath)) {
		Write-Output "Downloading $uri"
		Invoke-WebRequest -Uri $uri -OutFile $temporaryPath
		$actualHash = (Get-FileHash -LiteralPath $temporaryPath -Algorithm SHA256).Hash.ToLowerInvariant()
		if ($actualHash -ne $image.sha256) {
			throw "Void image SHA-256 mismatch. Actual: $actualHash; Expected: $($image.sha256)."
		}
		Move-Item -LiteralPath $temporaryPath -Destination $outputPath -Force
	} else {
		$actualHash = (Get-FileHash -LiteralPath $outputPath -Algorithm SHA256).Hash.ToLowerInvariant()
		if ($actualHash -ne $image.sha256) {
			throw "Existing Void image SHA-256 mismatch. Actual: $actualHash; Expected: $($image.sha256)."
		}
	}
}
finally {
	if (Test-Path -LiteralPath $temporaryPath) {
		Remove-Item -LiteralPath $temporaryPath -Force
	}
}

$verified = Get-Item -LiteralPath $outputPath
Write-Output "void_image=$($verified.FullName)"
Write-Output "void_image_bytes=$($verified.Length)"
Write-Output "void_image_sha256=$($image.sha256)"