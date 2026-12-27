$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$repository = 'hois56/SimplePDF'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{6F40E14D-6239-463D-9006-D027C4FF2139}_is1'
$app = $env:SIMPLEPDF_UPDATE_APP
$folder = $env:SIMPLEPDF_UPDATE_DIR
$setup = Join-Path $folder 'setup.exe'

function Get-InstalledVersion {
    $location = Get-ItemPropertyValue -LiteralPath $uninstallKey -Name InstallLocation -ErrorAction SilentlyContinue
    if (!$location) { return }
    $installed = [IO.Path]::GetFullPath((Join-Path $location 'SimplePDF.exe'))
    if ($app -ne $installed -or !(Test-Path -LiteralPath $installed -PathType Leaf)) { return }
    # Older local builds could replace the executable without updating DisplayVersion.
    return [version]([Diagnostics.FileVersionInfo]::GetVersionInfo($installed).ProductVersion.Trim())
}

function Find-Update([version]$installed) {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$repository/releases/latest" `
        -UserAgent 'SimplePDF-Updater' -Headers @{ Accept = 'application/vnd.github+json' } `
        -TimeoutSec 15 -MaximumRedirection 0 -UseBasicParsing
    if ($release.draft -ne $false -or $release.prerelease -ne $false -or $release.tag_name -cnotmatch '^v([0-9]+\.[0-9]+\.[0-9]+)$') { return }
    $version = [version]$Matches[1]
    if ($version -le $installed) { return }
    $name = "SimplePDF-Setup-$version.exe"
    $uri = "https://github.com/$repository/releases/download/v$version/$name"
    $asset = @($release.assets | Where-Object { $_.name -ceq $name -and $_.state -ceq 'uploaded' })
    if ($asset.Count -ne 1 -or $asset[0].browser_download_url -cne $uri -or
        $asset[0].digest -cnotmatch '^sha256:([0-9a-fA-F]{64})$' -or
        $asset[0].size -le 0 -or $asset[0].size -gt 512MB) {
        throw 'The release does not have a verifiable SimplePDF installer.'
    }
    $sha256 = $Matches[1]
    Invoke-WebRequest -Uri $uri -UserAgent 'SimplePDF-Updater' -UseBasicParsing -TimeoutSec 180 -OutFile $setup
    if ((Get-Item -LiteralPath $setup).Length -ne $asset[0].size -or
        (Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash -ne $sha256 -or
        [version]([Diagnostics.FileVersionInfo]::GetVersionInfo($setup).ProductVersion.Trim()) -ne $version) {
        throw 'Downloaded SimplePDF installer failed verification.'
    }
    $notes = if ($null -ne $release.body) { [string]$release.body } else { '' }
    [Console]::WriteLine((@{ version = $version.ToString(); sha256 = $sha256; notes = $notes.Trim() } | ConvertTo-Json -Compress))
}

function Install-Update {
    $viewer = Get-Process -Id ([int]$env:SIMPLEPDF_UPDATE_PID) -ErrorAction SilentlyContinue
    if ($viewer -and !$viewer.WaitForExit(120000)) { throw 'SimplePDF did not exit.' }
    $version = [version]$env:SIMPLEPDF_UPDATE_VERSION
    $installed = Get-InstalledVersion
    if (!$installed -or $version -le $installed) { return }
    $log = Join-Path $env:LOCALAPPDATA 'SimplePDF\update-install.log'
    New-Item -ItemType Directory -Path (Split-Path -Parent $log) -Force | Out-Null
    $logArgument = '/LOG={0}{1}{0}' -f [char]34, $log
    # Keep the verified installer open for reading until Setup exits.
    $stream = [IO.File]::Open($setup, 'Open', 'Read', 'Read')
    try {
        if ((Get-FileHash -InputStream $stream -Algorithm SHA256).Hash -ne $env:SIMPLEPDF_UPDATE_SHA256) {
            throw 'The SimplePDF installer changed before installation.'
        }
        $result = Start-Process -FilePath $setup -WorkingDirectory $folder -WindowStyle Hidden -PassThru `
            -ArgumentList '/AUTOUPDATE=1','/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART','/NOCLOSEAPPLICATIONS',$logArgument
        # Setup relaunches the viewer, so wait only for the installer process.
        $result.WaitForExit()
        if ($result.ExitCode -ne 0 -or (Get-InstalledVersion) -ne $version) {
            throw "SimplePDF update failed (setup exit code $($result.ExitCode)). See $log"
        }
    } finally { $stream.Dispose() }
}

try {
    if ($env:SIMPLEPDF_UPDATE_MODE -eq 'install') {
        Install-Update
    } else {
        $installed = Get-InstalledVersion
        if ($installed) { Find-Update $installed }
    }
} catch {
    if ($env:SIMPLEPDF_UPDATE_MODE -eq 'install') {
        $log = Join-Path $env:LOCALAPPDATA 'SimplePDF\update-error.log'
        New-Item -ItemType Directory -Path (Split-Path -Parent $log) -Force | Out-Null
        $_.Exception.Message | Set-Content -LiteralPath $log -Encoding UTF8
    }
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
} finally {
    if ($env:SIMPLEPDF_UPDATE_MODE -eq 'install') {
        try {
            [IO.File]::Delete($setup)
            [IO.Directory]::Delete($folder)
        } catch [IO.IOException], [UnauthorizedAccessException] {
            # A locked setup file or an extra file in the temp folder does not change the install result.
        }
    }
}
