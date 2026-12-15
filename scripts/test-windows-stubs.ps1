[CmdletBinding()]
param(
    [Parameter(Mandatory, ParameterSetName = 'Local')] [string] $Archive,
    [Parameter(Mandatory, ParameterSetName = 'Published')] [string] $Tag
)

# @ref LLP 0022#2-settled-design — exercise the Windows bytecode archive as an end user.
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if ($Archive) { $Archive = (Resolve-Path $Archive).Path }
$work = [System.IO.Directory]::CreateTempSubdirectory('ibex-release-').FullName
Push-Location $work
try {
    $env:PATH = "$env:SystemRoot\System32"
    $env:IBEX_STUBS_DIR = "$work\inputs\stubs"
    New-Item -ItemType Directory inputs, output | Out-Null
    if ($Tag) {
        $Archive = "$work\inputs\release.tar.gz"
        $url = "https://github.com/$env:GITHUB_REPOSITORY/releases/download/$Tag/ibex-stubs-windows-x64.tar.gz"
        curl.exe --fail --location --retry 3 --output $Archive $url
    }
    tar.exe -xzf $Archive -C inputs
    $package = "$work\inputs\windows-x64"
    $cli = "$package\ibex.exe"
    $manifest = Get-Content "$package\SHA256SUMS.txt"
    foreach ($name in 'ibex', 'ibex-stub-cli', 'ibex-stub-crypto', 'ibex-stub-net', 'ibex-stub-sqlite') {
        $sum = (Get-FileHash "$package\$name.exe" -Algorithm SHA256).Hash
        # GNU sha256sum marks binary entries with an asterisk on Windows.
        if ("$sum *$name.exe" -notin $manifest -and "$sum  $name.exe" -notin $manifest) {
            throw "Missing or incorrect SHA-256 for $name.exe"
        }
    }
    if ($Tag) {
        Move-Item $cli inputs/ibex.exe
        $cli = "$work\inputs\ibex.exe"
        Remove-Item -LiteralPath $package -Recurse
        & $cli stubs pull host --version $Tag --repo $env:GITHUB_REPOSITORY
    }

    Set-Content inputs/answer.ts 'export const answer: number = 42;'
    Set-Content inputs/main.ts 'import { answer } from "./answer.ts"; console.log("ibex28", answer);'
    & $cli build inputs/main.ts -o output/app.exe
    Remove-Item -LiteralPath "$work\inputs" -Recurse
    Set-Location output
    $result = & .\app.exe
    if (($result -join "`n") -cne 'ibex28 42') { throw "Unexpected standalone output: $result" }
    Write-Output $result
} finally {
    Pop-Location
    Remove-Item -LiteralPath $work -Recurse -Force
}
