#Requires -Version 7.0
param(
    [Parameter(Mandatory)][string]$InnoCompiler,
    [Parameter(Mandatory)][string]$OutputDirectory
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$compiler = (Resolve-Path -LiteralPath $InnoCompiler).Path
$output = [IO.Path]::GetFullPath($OutputDirectory)
if (Test-Path -LiteralPath $output) { throw '未作成の出力先を指定してください。' }
$definition = Get-Content (Join-Path $root 'tool.json') -Raw | ConvertFrom-Json
$version = $definition.version
if ($version -notmatch '^\d+\.\d+\.\d+$' -or $definition.id -cne 'chuwitch-window' -or
    $definition.appId -cne 'KotorinToys.ChuwitchWindow' -or $definition.installedExecutable -cne 'ChuwitchWindow.exe') {
    throw '配布用の製品定義が不正です。'
}
$exe = Get-Item -LiteralPath (Join-Path $root 'src-tauri/target/release/chuwitchwindow.exe')
$info = $exe.VersionInfo
if ($info.ProductName -cne 'ChuwitchWindow' -or "$($info.FileMajorPart).$($info.FileMinorPart).$($info.FileBuildPart)" -ne $version) {
    throw '実行ファイルと配布定義の製品名・バージョンが一致しません。'
}
$payload = Join-Path $output 'payload'
New-Item -ItemType Directory -Path "$payload/docs" -Force | Out-Null
Copy-Item -LiteralPath $exe.FullName -Destination "$payload/ChuwitchWindow.exe"
foreach ($file in 'tool.json', 'README.md', 'LICENSE') {
    Copy-Item -LiteralPath (Join-Path $root $file) -Destination $payload
}
foreach ($file in 'USERS_GUIDE.md', 'FAQ.md', 'ChuwitchWindowTop.png', 'images') {
    Copy-Item -LiteralPath (Join-Path $root "docs/$file") -Destination "$payload/docs" -Recurse
}
& $compiler --quiet-progress "--define=ProductVersion=$version" "--define=Payload=$payload" "--define=OutputDirectory=$output" (Join-Path $root 'installers/ChuwitchWindow.iss')
if ($LASTEXITCODE) { throw 'インストーラーの生成に失敗しました。' }
$name = "ChuwitchWindow-$version-setup.exe"
$hash = (Get-FileHash -LiteralPath (Join-Path $output $name)).Hash.ToLowerInvariant()
[ordered]@{
    schemaVersion = 1
    distributionStatus = 'published'
    packages = @([ordered]@{
        id = $definition.id
        name = $definition.name
        version = $version
        appId = $definition.appId
        file = $name
        sha256 = $hash
        signature = 'unsigned-public-build'
    })
} | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath "$output/ChuwitchWindow-packages.json" -Encoding utf8
"$hash  $name" | Set-Content -LiteralPath "$output/ChuwitchWindow-SHA256SUMS.txt" -Encoding utf8
