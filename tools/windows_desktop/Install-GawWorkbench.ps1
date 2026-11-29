param(
    [string]$PackageRoot = $PSScriptRoot,
    [string]$InstallRoot = (Join-Path $env:LOCALAPPDATA 'Programs\Game Asset Workbench'),
    [switch]$NoShortcuts
)

$ErrorActionPreference = 'Stop'
$package = (Resolve-Path -LiteralPath $PackageRoot).Path
$install = [IO.Path]::GetFullPath($InstallRoot)
if ($install.Equals($package, [StringComparison]::OrdinalIgnoreCase) -or
    $install.StartsWith($package.TrimEnd('\') + '\', [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Install GAW outside the extracted download folder.'
}
$version = (Get-Content -LiteralPath (Join-Path $package 'release-version.txt') -Raw).Trim()
if ($version -notmatch '^(v[0-9]+\.[0-9]+\.[0-9]+(?:-rc\.[0-9]+)?|dev-[0-9a-f]{7,40})$') {
    throw 'This download has an invalid release version.'
}
foreach ($required in 'Game Asset Workbench.exe', 'gaw.exe', 'tools\audio_library.py',
    'tools\audio_native_effects.py', 'tools\gaw-native-audio-host.exe', 'runtime\python\python.exe') {
    if (!(Test-Path -LiteralPath (Join-Path $package $required) -PathType Leaf)) {
        throw "Extract the entire GAW Windows download. Missing $required."
    }
}

$releases = Join-Path $install 'releases'
[IO.Directory]::CreateDirectory($releases) | Out-Null
foreach ($folder in $install, $releases) {
    if ((Get-Item -LiteralPath $folder).Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw 'Choose a regular GAW install folder.'
    }
}
$executable = 'Game Asset Workbench.exe'
$destination = Join-Path $releases $version
if (Test-Path -LiteralPath $destination) {
    if ((Get-Item -LiteralPath $destination).Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw 'This release folder is a directory link.'
    }
    $sourceHash = (Get-FileHash -LiteralPath (Join-Path $package $executable)).Hash
    $installedHash = (Get-FileHash -LiteralPath (Join-Path $destination $executable)).Hash
    if ($sourceHash -ne $installedHash) {
        throw 'A different build already uses this version. Install a new release version.'
    }
} else {
    $stage = Join-Path $releases ('.install-' + [Guid]::NewGuid().ToString('N'))
    [IO.Directory]::CreateDirectory($stage) | Out-Null
    Get-ChildItem -LiteralPath $package -Force | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination $stage -Recurse
    }
    [IO.Directory]::Move($stage, $destination)
}

$launcher = Join-Path $destination $executable
if (!$NoShortcuts) {
    $shell = New-Object -ComObject WScript.Shell
    $name = 'Game Asset Workbench.lnk'
    $shortcuts = @(
        (Join-Path ([Environment]::GetFolderPath('Programs')) $name),
        (Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) $name)
    )
    foreach ($path in $shortcuts) {
        $link = $shell.CreateShortcut($path)
        if ((Test-Path -LiteralPath $path) -and
            (!$link.TargetPath.StartsWith($releases + '\', [StringComparison]::OrdinalIgnoreCase) -or
             [IO.Path]::GetFileName($link.TargetPath) -ne $executable)) {
            throw "A shortcut named $name already points to another app. Move it before installing."
        }
        $link.TargetPath = $launcher
        $link.WorkingDirectory = $destination
        $link.IconLocation = "$launcher,0"
        $link.Description = 'Game Asset Workbench'
        $link.Save()
    }

    $ffmpeg = Get-Command ffmpeg.exe -CommandType Application -ErrorAction SilentlyContinue
    if ($ffmpeg) {
        $settings = Join-Path $env:LOCALAPPDATA 'Game Asset Workbench\Audio Studio'
        [IO.Directory]::CreateDirectory($settings) | Out-Null
        $ffmpegSetting = Join-Path $settings 'ffmpeg-folder.txt'
        if (!(Test-Path -LiteralPath $ffmpegSetting)) {
            [IO.File]::WriteAllText($ffmpegSetting, (Split-Path -Parent $ffmpeg.Source))
        }
    }
}

Write-Output $launcher
