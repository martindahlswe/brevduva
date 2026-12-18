#ps1_sysnative
# First-boot setup of brevduva-ci-win (Windows Server 2025), run by cloudbase-init as LocalSystem. create.sh fills in
# __RUNNER_TOKEN__ (a registration token, valid one hour) when it starts the machine: the token is never in git.
# Everything the CI and Release jobs need is installed once and kept: the machine is not rebuilt between jobs.
# Every download is checked: by its SHA-256 (pinned here) or, for Microsoft's own installers, by a valid Microsoft
# signature.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
New-Item -ItemType Directory -Force C:\ProgramData\brevduva-ci | Out-Null
Start-Transcript -Append C:\ProgramData\brevduva-ci\setup.log

$Repo = 'martindahlswe/brevduva'
$RunnerName = 'brevduva-ci-win'
$RunnerLabels = 'brevduva-windows'
$RunnerToken = '__RUNNER_TOKEN__'
$Downloads = @{
  runner = @('https://github.com/actions/runner/releases/download/v2.339.1/actions-runner-win-x64-2.339.1.zip', 'f9db00513c1fd98332b2a58c3a4ddc9598074e90f729f465c71a3057048ec54d')
  git    = @('https://github.com/git-for-windows/git/releases/download/v2.56.1.windows.2/Git-2.56.1.2-64-bit.exe', '4666c08263a3d9e2b2631cc27a4b4b4fac67ce9815470b8fe10219dc09bd8b1f')
  llvm   = @('https://github.com/llvm/llvm-project/releases/download/llvmorg-23.1.7/LLVM-23.1.7-win64.msi', 'cd0b22824b56c238f1049d87d62e849469b1cc8e8101b594e1d96d66d12ddbac')
  cmake  = @('https://github.com/Kitware/CMake/releases/download/v4.5.1/cmake-4.5.1-windows-x86_64.msi', '0041a25845bc8c399b42d20f836616cb0b7020a8605348c089563bbc0c023356')
  gh     = @('https://github.com/cli/cli/releases/download/v2.108.0/gh_2.108.0_windows_amd64.msi', '1b2c948f86d2735862ba60198e206139b8e1ddfe26e88f14d8278da8495dfa5c')
  # Node as in .nvmrc (GitHub's runners have one too: pnpm/action-setup runs npm before setup-node)
  node   = @('https://nodejs.org/dist/v26.14.0/node-v26.14.0-x64.msi', '15733229f9d24a1f152926ec7fe0ecde91060df53f260eef24ddcb24767237c5')
  # 7-Zip: src-tauri/checks/bundle-contents.sh lists the NSIS installer's files with it
  sevenzip = @('https://github.com/ip7z/7zip/releases/download/26.06/7z2606-x64.msi', '6dc822569e777d9a3ecd5ffcbc22b55600af87e6c5d9810a64e8566cf5a4af9f')
}
$Tmp = 'C:\ProgramData\brevduva-ci\downloads'
New-Item -ItemType Directory -Force $Tmp | Out-Null

function Get-Checked($name) {
  $url, $sha = $Downloads[$name]
  $out = Join-Path $Tmp ([IO.Path]::GetFileName($url))
  Invoke-WebRequest -UseBasicParsing $url -OutFile $out
  $got = (Get-FileHash $out -Algorithm SHA256).Hash
  if ($got -ne $sha) { throw "$name`: SHA-256 $got is not $sha" }
  return $out
}
function Get-Microsoft($url, $file) {
  $out = Join-Path $Tmp $file
  Invoke-WebRequest -UseBasicParsing $url -OutFile $out
  $sig = Get-AuthenticodeSignature $out
  if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation') { throw "$file is not signed by Microsoft" }
  return $out
}
function Invoke-Installer($exe, $arguments) {
  $p = Start-Process -FilePath $exe -ArgumentList $arguments -Wait -PassThru
  if ($p.ExitCode -notin 0, 3010) { throw "$exe exited with $($p.ExitCode)" }
}
function Add-MachinePath($dir) {
  $path = [Environment]::GetEnvironmentVariable('Path', 'Machine')
  if (($path -split ';') -notcontains $dir) { [Environment]::SetEnvironmentVariable('Path', "$path;$dir", 'Machine') }
}

# Microsoft Defender: don't scan the runner's folders (the checkout and its build output)
# or the Rust toolchain. Scanning every file the build writes made a Windows build
# about 10 minutes slower than on GitHub's machines, which skip it too. Defender stays
# on for everything else.
Add-MpPreference -ExclusionPath 'C:\actions-runner', 'C:\rust'

# Long paths (node_modules, Cargo's build folders)
Set-ItemProperty HKLM:\SYSTEM\CurrentControlSet\Control\FileSystem -Name LongPathsEnabled -Value 1

# Visual Studio Build Tools: MSVC, the Windows SDK (the Rust build and llama.cpp's C++)
$vs = Get-Microsoft 'https://aka.ms/vs/17/release/vs_buildtools.exe' 'vs_buildtools.exe'
Invoke-Installer $vs '--quiet --wait --norestart --nocache --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended'

# WebView2 (the app's window; the start check needs it)
$wv = Get-Microsoft 'https://go.microsoft.com/fwlink/p/?LinkId=2124703' 'MicrosoftEdgeWebview2Setup.exe'
Invoke-Installer $wv '/silent /install'

# Git, with bash for the workflows' `shell: bash` steps (Git\bin only: Git\usr\bin has a link.exe that hides MSVC's)
Invoke-Installer (Get-Checked git) '/VERYSILENT /NORESTART /NOCANCEL /SP- /SUPPRESSMSGBOXES'
Add-MachinePath 'C:\Program Files\Git\bin'
& 'C:\Program Files\Git\bin\git.exe' config --system core.longpaths true

# LLVM (libclang for bindgen, clang), CMake (llama.cpp), gh (the release upload), Node, 7-Zip
Invoke-Installer msiexec.exe "/i `"$(Get-Checked llvm)`" /qn /norestart"
Add-MachinePath 'C:\Program Files\LLVM\bin'
Invoke-Installer msiexec.exe "/i `"$(Get-Checked cmake)`" /qn /norestart ADD_CMAKE_TO_PATH=System"
Invoke-Installer msiexec.exe "/i `"$(Get-Checked gh)`" /qn /norestart"
Invoke-Installer msiexec.exe "/i `"$(Get-Checked node)`" /qn /norestart"
Invoke-Installer msiexec.exe "/i `"$(Get-Checked sevenzip)`" /qn /norestart"
Add-MachinePath 'C:\Program Files\7-Zip'

# Rust, for the whole machine (the jobs run `rustup toolchain install stable` themselves)
[Environment]::SetEnvironmentVariable('RUSTUP_HOME', 'C:\rust\rustup', 'Machine')
[Environment]::SetEnvironmentVariable('CARGO_HOME', 'C:\rust\cargo', 'Machine')
$env:RUSTUP_HOME = 'C:\rust\rustup'; $env:CARGO_HOME = 'C:\rust\cargo'
$rustup = Join-Path $Tmp 'rustup-init.exe'
Invoke-WebRequest -UseBasicParsing 'https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe' -OutFile $rustup
# (served as binary/octet-stream: read from a file, not the response's Content, which would be bytes)
Invoke-WebRequest -UseBasicParsing 'https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe.sha256' -OutFile "$rustup.sha256"
$want = ((Get-Content -Raw "$rustup.sha256").Trim() -split '\s+')[0]
if ($want -notmatch '^[0-9a-fA-F]{64}$') { throw "rustup-init: no SHA-256 in its .sha256 file" }
if ((Get-FileHash $rustup -Algorithm SHA256).Hash -ne $want) { throw 'rustup-init: SHA-256 does not match' }
Invoke-Installer $rustup '-y --profile minimal --default-toolchain stable --no-modify-path'
Add-MachinePath 'C:\rust\cargo\bin'

# The account the jobs run as: local, not an administrator. It signs in at boot and the runner runs in its desktop
# session, as on GitHub's Windows runners: the app's start check needs a desktop (as a service, in session 0, the app
# didn't quit). Its password is made here, at random, and kept only where Windows' automatic sign-in reads it.
$bytes = New-Object byte[] 24
[Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
$pw = [Convert]::ToBase64String($bytes) + 'aA1!'
New-LocalUser -Name runner -Password (ConvertTo-SecureString $pw -AsPlainText -Force) -PasswordNeverExpires -AccountNeverExpires -Description 'Brevduva CI runner' | Out-Null
Add-LocalGroupMember -Group Users -Member runner
$winlogon = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon'
Set-ItemProperty $winlogon -Name AutoAdminLogon -Value '1'
Set-ItemProperty $winlogon -Name DefaultUserName -Value 'runner'
Set-ItemProperty $winlogon -Name DefaultDomainName -Value $env:COMPUTERNAME
Set-ItemProperty $winlogon -Name DefaultPassword -Value $pw
$pw = $null; $bytes = $null
# (New-Item -Force would empty a key that is there: only make the ones missing)
foreach ($k in 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System', 'HKLM:\SOFTWARE\Microsoft\ServerManager') {
  if (-not (Test-Path $k)) { New-Item $k | Out-Null }
}
Set-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System' -Name DisableCAD -Value 1 -Type DWord
Set-ItemProperty 'HKLM:\SOFTWARE\Microsoft\ServerManager' -Name DoNotOpenServerManagerAtLogon -Value 1 -Type DWord
# the jobs install toolchains and fill Cargo's cache
icacls C:\rust /grant 'runner:(OI)(CI)M' /T /Q | Out-Null

# The guard: GitHub runs it before every job. Only this repository's pushes to main, its release tags and runs
# started by hand (which need write access) get this machine; any other job (a pull request, a fork's above all) is
# refused before a single step runs. In Program Files, which the jobs' account can't write to.
$GuardDir = 'C:\Program Files\brevduva-ci'
New-Item -ItemType Directory -Force $GuardDir | Out-Null
@'
$want = 'martindahlswe/brevduva'
function Refuse($why) { Write-Output "::error::brevduva-ci runner: refused ($why): only pushes to main, v* tags and manual runs of $want run here"; exit 1 }
if ($env:GITHUB_REPOSITORY -ne $want) { Refuse "repository $($env:GITHUB_REPOSITORY)" }
switch ($env:GITHUB_EVENT_NAME) {
  'push' { if ($env:GITHUB_REF -ne 'refs/heads/main' -and $env:GITHUB_REF -notlike 'refs/tags/v*') { Refuse "push to $($env:GITHUB_REF)" } }
  'workflow_dispatch' { }
  default { Refuse "event $($env:GITHUB_EVENT_NAME)" }
}
Write-Output "brevduva-ci runner: $($env:GITHUB_EVENT_NAME) on $($env:GITHUB_REF) by $($env:GITHUB_ACTOR): allowed"
exit 0
'@ | Set-Content -Encoding UTF8 "$GuardDir\guard.ps1"

# The runner, in the runner account's desktop session, with the machine's new PATH
$env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine')
$RunnerDir = 'C:\actions-runner'
New-Item -ItemType Directory -Force $RunnerDir | Out-Null
Add-Type -AssemblyName System.IO.Compression.FileSystem
[IO.Compression.ZipFile]::ExtractToDirectory((Get-Checked runner), $RunnerDir)
Set-Content -Encoding ASCII "$RunnerDir\.env" "ACTIONS_RUNNER_HOOK_JOB_STARTED=$GuardDir\guard.ps1"
Push-Location $RunnerDir
& .\config.cmd --unattended --replace --url "https://github.com/$Repo" --token $RunnerToken --name $RunnerName --labels $RunnerLabels --work _work
if ($LASTEXITCODE -ne 0) { throw "config.cmd exited with $LASTEXITCODE" }
Pop-Location
$RunnerToken = $null
icacls $RunnerDir /grant 'runner:(OI)(CI)M' /T /Q | Out-Null
# the .env (the guard) only for administrators to change
icacls "$RunnerDir\.env" /inheritance:r /grant 'BUILTIN\Administrators:F' 'NT AUTHORITY\SYSTEM:F' 'runner:R' | Out-Null
# started when the runner account signs in (after the restart below, so no job is cut off by it), again if it stops
$action = New-ScheduledTaskAction -Execute 'C:\Windows\System32\cmd.exe' -Argument '/c run.cmd' -WorkingDirectory $RunnerDir
$trigger = New-ScheduledTaskTrigger -AtLogOn -User runner
$principal = New-ScheduledTaskPrincipal -UserId runner -LogonType Interactive -RunLevel Limited
$settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew
Register-ScheduledTask -TaskName 'brevduva-ci-runner' -Action $action -Trigger $trigger -Principal $principal -Settings $settings | Out-Null

Remove-Item -Recurse -Force $Tmp
Write-Output 'brevduva-ci-win: setup done'
Stop-Transcript
# 1001: cloudbase-init restarts the machine (Visual Studio asks for it) and doesn't run this again
exit 1001
