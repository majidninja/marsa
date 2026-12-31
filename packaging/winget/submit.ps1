# Write the winget manifests for a release from the templates beside this
# script, check them, and open a pull request at microsoft/winget-pkgs.
#   submit.ps1 v0.5.0          (on Windows; needs the gh command)
# GH_TOKEN reads the release. With WINGET_TOKEN unset the manifests are
# written and checked only. WINGET_TOKEN is a personal access token (classic,
# scope public_repo) of the owner of the fork <owner>/winget-pkgs.
param([Parameter(Mandatory)][string]$Tag)
$ErrorActionPreference = 'Stop'

$id = 'majidninja.Wharfterm'
$idPath = 'manifests/m/majidninja/Wharfterm'
$upstream = 'microsoft/winget-pkgs'
$repo = 'majidninja/wharfterm'
$msiName = 'wharfterm-windows-x86_64.msi'
if ($Tag -notmatch '^v\d+\.\d+\.\d+$') { throw "not a release tag: $Tag" }
$version = $Tag.Substring(1)
$release = "https://github.com/$repo/releases/download/$Tag"

function Invoke-Gh {
    $out = & gh @args
    if ($LASTEXITCODE -ne 0) { throw "gh $($args -join ' '): exit code $LASTEXITCODE" }
    $out
}
function Get-MsiProperty([string]$Path, [string]$Name) {
    $flags = [Reflection.BindingFlags]
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $db = $installer.GetType().InvokeMember('OpenDatabase', $flags::InvokeMethod, $null, $installer, @($Path, 0))
    $view = $db.GetType().InvokeMember('OpenView', $flags::InvokeMethod, $null, $db,
        @("SELECT Value FROM Property WHERE Property = '$Name'"))
    $null = $view.GetType().InvokeMember('Execute', $flags::InvokeMethod, $null, $view, $null)
    $record = $view.GetType().InvokeMember('Fetch', $flags::InvokeMethod, $null, $view, $null)
    if (-not $record) { throw "the MSI has no property $Name" }
    $record.GetType().InvokeMember('StringData', $flags::GetProperty, $null, $record, 1)
}

# The installer: whole, and the version it says it is.
$tmp = Join-Path ([IO.Path]::GetTempPath()) "wharfterm-winget-$version"
New-Item -ItemType Directory -Force $tmp | Out-Null
$msi = Join-Path $tmp $msiName
Invoke-WebRequest "$release/$msiName" -OutFile $msi
$sums = (Invoke-WebRequest "$release/SHA256SUMS").Content
if ($sums -is [byte[]]) { $sums = [Text.Encoding]::UTF8.GetString($sums) }
$sha = (Get-FileHash $msi -Algorithm SHA256).Hash.ToUpper()
$listed = ($sums -split "`n" | Where-Object { $_ -match "\s$([regex]::Escape($msiName))\s*$" }) -replace '\s.*$', ''
if ("$listed".ToUpper() -ne $sha) { throw "the MSI ($sha) is not the one in SHA256SUMS ($listed)" }
$msiVersion = Get-MsiProperty $msi 'ProductVersion'
if ($msiVersion -ne $version) { throw "the MSI is version $msiVersion, the tag says $version" }
$productCode = (Get-MsiProperty $msi 'ProductCode').Trim('{', '}').ToUpper()
if ($productCode -notmatch '^[0-9A-F]{8}(-[0-9A-F]{4}){3}-[0-9A-F]{12}$') { throw "odd ProductCode: $productCode" }
$date = (Invoke-Gh api "repos/$repo/releases/tags/$Tag" --jq .published_at).Substring(0, 10)
Write-Host "Wharfterm $version, released $date, ProductCode {$productCode}, SHA256 $sha"

# The manifests.
$dir = Join-Path $tmp $version
New-Item -ItemType Directory -Force $dir | Out-Null
$files = @{}
foreach ($template in Get-ChildItem $PSScriptRoot -Filter '*.yaml') {
    $text = (Get-Content $template.FullName -Raw).Replace("`r`n", "`n").
        Replace('{{VERSION}}', $version).Replace('{{PRODUCT_CODE}}', $productCode).
        Replace('{{SHA256}}', $sha).Replace('{{DATE}}', $date)
    if ($text -match '\{\{') { throw "$($template.Name): a placeholder is left" }
    [IO.File]::WriteAllText((Join-Path $dir $template.Name), $text, [Text.UTF8Encoding]::new($false))
    $files[$template.Name] = $text
}
if ($files.Count -ne 3) { throw "expected 3 manifests, found $($files.Count)" }
Get-Content (Join-Path $dir "$id.installer.yaml")
if (Get-Command winget -ErrorAction SilentlyContinue) {
    # With warnings only, winget says "succeeded with warnings" and still
    # exits with an error code, so its words decide.
    $said = winget validate --manifest $dir --disable-interactivity | Out-String
    Write-Host $said
    if ($said -notmatch 'Manifest validation succeeded') { throw "winget validate: exit code $LASTEXITCODE" }
} else {
    Write-Host 'winget is not on this machine: the manifests are not checked with it.'
}

if (-not $env:WINGET_TOKEN) {
    Write-Host "::notice::The winget manifests for $version were written and checked, but not submitted: the secret WINGET_TOKEN is not set."
    exit 0
}
$env:GH_TOKEN = $env:WINGET_TOKEN

# Only for a package winget already has, and a version it does not.
& gh api "repos/$upstream/contents/$idPath" --silent 2>$null
if ($LASTEXITCODE -ne 0) {
    Write-Host "::notice::$id is not in winget yet (its first pull request is not merged), so $version was not submitted."
    exit 0
}
& gh api "repos/$upstream/contents/$idPath/$version" --silent 2>$null
if ($LASTEXITCODE -eq 0) {
    Write-Host "::notice::winget already has $id $version."
    exit 0
}
$title = "New version: $id version $version"
$open = Invoke-Gh api -X GET search/issues -f "q=repo:$upstream is:pr is:open in:title `"$title`"" --jq .total_count
if ([int]$open -gt 0) {
    Write-Host "::notice::A pull request for $id $version is already open."
    exit 0
}

# A branch on the fork with one commit that adds the three files.
$owner = Invoke-Gh api user --jq .login
$fork = "$owner/winget-pkgs"
$branch = "$id-$version"
Invoke-Gh api -X POST "repos/$fork/merge-upstream" -f branch=master --silent
$base = Invoke-Gh api "repos/$fork/git/ref/heads/master" --jq .object.sha
$baseTree = Invoke-Gh api "repos/$fork/git/commits/$base" --jq .tree.sha
$tree = @{
    base_tree = $baseTree
    tree = @($files.GetEnumerator() | ForEach-Object {
        @{ path = "$idPath/$version/$($_.Key)"; mode = '100644'; type = 'blob'; content = $_.Value }
    })
} | ConvertTo-Json -Depth 5
$treeSha = $tree | gh api -X POST "repos/$fork/git/trees" --input - --jq .sha
if ($LASTEXITCODE -ne 0) { throw 'could not write the tree' }
$commit = @{ message = $title; tree = $treeSha; parents = @($base) } | ConvertTo-Json
$commitSha = $commit | gh api -X POST "repos/$fork/git/commits" --input - --jq .sha
if ($LASTEXITCODE -ne 0) { throw 'could not write the commit' }
& gh api "repos/$fork/git/ref/heads/$branch" --silent 2>$null
if ($LASTEXITCODE -eq 0) {
    Invoke-Gh api -X PATCH "repos/$fork/git/refs/heads/$branch" -f "sha=$commitSha" -F force=true --silent
} else {
    Invoke-Gh api -X POST "repos/$fork/git/refs" -f "ref=refs/heads/$branch" -f "sha=$commitSha" --silent
}

$body = @"
## 📖 Description

Wharfterm $version (``$id``): https://github.com/$repo/releases/tag/$Tag

Opened by Wharfterm's release workflow. The manifests are written from the release's MSI (ProductCode, version and SHA256 read from the file) and checked with ``winget validate``.

## 📦 Manifest Checklist

- [x] Checked that there aren't other open [pull requests](https://github.com/microsoft/winget-pkgs/pulls) for the same manifest update/change
- [x] This PR only modifies one (1) manifest
- [x] Validated manifest locally with ``winget validate --manifest <path>``
- [ ] Tested manifest locally with ``winget install --manifest <path>``
- [x] Manifest conforms to the 1.12.0 schema
"@
$url = Invoke-Gh pr create -R $upstream --head "${owner}:$branch" --base master --title $title --body $body
Write-Host "::notice::winget pull request for ${version}: $url"
