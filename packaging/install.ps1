$ErrorActionPreference = "Stop"
$from = if ($env:SCUBADIVE_RELEASE) { $env:SCUBADIVE_RELEASE } else { "https://github.com/@REPOSITORY@/releases/latest/download" }
$name = "scubadive-windows-x64.zip"
$work = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid())
New-Item -ItemType Directory $work | Out-Null
try {
  $zip = Join-Path $work $name
  Invoke-WebRequest -UseBasicParsing "$from/$name" -OutFile $zip
  $sums = (Invoke-WebRequest -UseBasicParsing "$from/SHA256SUMS").Content
  if ($sums -is [byte[]]) { $sums = [Text.Encoding]::UTF8.GetString($sums) }
  $line = $sums -split "`n" | Where-Object { $_ -match "\s$([regex]::Escape($name))\s*$" } | Select-Object -First 1
  if (-not $line) { throw "No checksum for $name" }
  $want = ($line -split "\s+")[0]
  $got = (Get-FileHash -Algorithm SHA256 $zip).Hash
  if ($got -ne $want) { throw "Checksum mismatch for $name" }
  $bin = Join-Path $env:LOCALAPPDATA "Programs\ScubaDive"
  New-Item -ItemType Directory -Force $bin | Out-Null
  Expand-Archive -Force $zip $bin
  Write-Host "Installed $bin\scubadive.exe"
  $path = [Environment]::GetEnvironmentVariable("Path", "User")
  if (($path -split ";") -notcontains $bin) {
    [Environment]::SetEnvironmentVariable("Path", (@($path, $bin) | Where-Object { $_ }) -join ";", "User")
    Write-Host "Added it to your PATH. Open a new terminal to use it."
  }
} finally {
  Remove-Item -Recurse -Force $work
}
