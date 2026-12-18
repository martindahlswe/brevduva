# Self-hosted runners (OpenStack)

Two build machines on the maintainer's OpenStack project (Cleura, region Sto2) run Brevduva's Linux and Windows
package jobs for `main` and the release tags. macOS and the small jobs stay on GitHub's runners, and so does every
pull request.

| Machine | System | Size | Disk | Runner label |
|---|---|---|---|---|
| `brevduva-ci-linux` | Ubuntu 22.04 (the release's oldest supported Ubuntu) | b.16c32gb | 120 GB | `brevduva-linux` |
| `brevduva-ci-win` | Windows Server 2025 Standard (licence through the cloud's image) | b.16c32gb | 150 GB | `brevduva-windows` |

The machines are kept between jobs, not rebuilt: tools, Cargo's downloads and the Rust build (`target/`) stay, so a
run starts warm. Each runs one job at a time.

## What exists

All named `brevduva-ci-*`; `config.sh` has the names and sizes.

- network `brevduva-ci-net`, subnet `brevduva-ci-subnet` (10.42.0.0/24), router `brevduva-ci-router` (gateway on
  `ext-net`, for outbound traffic)
- security group `brevduva-ci-egress`: outbound only, no inbound rules; no floating IPs, no SSH
- servers `brevduva-ci-linux` and `brevduva-ci-win`, each with a boot volume deleted with it
- on GitHub: the repository's self-hosted runners `brevduva-ci-linux` and `brevduva-ci-win`

## Security

The repository is public, and a pull request's workflow could otherwise ask for these machines. Three layers:

1. **The workflows** send only pushes to `main`, release tags and runs started by hand to these runners, and only when
   the repository variable `BREVDUVA_SELF_HOSTED` is `on`. Pull requests always run on GitHub's runners.
2. **The guard on each machine** (`/opt/brevduva-ci/guard.sh`, `C:\Program Files\brevduva-ci\guard.ps1`), which the
   runner runs before every job (`ACTIONS_RUNNER_HOOK_JOB_STARTED`). It refuses any job that isn't this
   repository's push to `main` or a `v*` tag, or a run started by hand (that needs write access). A pull request that
   edits a workflow to ask for these runners is refused before its first step: the guard is on the machine, not in
   the repository.
3. **The repository setting** Settings → Actions → General → "Fork pull request workflows from outside collaborators"
   → "Require approval for all external contributors".

The release job gets the updater signing key on these machines, so nothing but the guard's allowed jobs may ever run
on them. Jobs run as an account without administrator rights (Linux: `runner`, in the `docker` group; Windows: the
local `runner` account). On Windows that account signs in by itself at boot and the runner starts in its desktop
session (a scheduled task), as on GitHub's runners: the app's start check needs a desktop. Its password is made at
random on the machine, kept only in Windows' automatic sign-in setting, and never leaves it; the machine takes no
inbound connections. Microsoft Defender doesn't scan `C:\actions-runner` (the checkout and its build) or
`C:\rust` (the Rust toolchain), which roughly doubled a Windows build's time; it stays on for the rest of the
machine.

Registration tokens: `create.sh` asks GitHub for one (valid one hour), writes it only into a private temporary copy
of the setup script given to the machine as user-data, and deletes the copy. Nothing secret is in this folder.

## Use

```bash
ops/runners/create.sh network     # once
ops/runners/create.sh linux       # or windows: a new machine, set up from linux-setup.sh / windows-setup.ps1
```

Setup takes about 10 minutes on Linux and 30–45 on Windows (Visual Studio Build Tools); the runner shows up under
Settings → Actions → Runners when it's done. Logs: `/var/log/brevduva-ci-setup.log`,
`C:\ProgramData\brevduva-ci\setup.log` (`openstack console log show brevduva-ci-linux` shows Linux's too).

Switch the jobs over: Settings → Secrets and variables → Actions → Variables → `BREVDUVA_SELF_HOSTED` = `on`.
Back to GitHub's runners (a machine is down, say): set it to `off`. Jobs waiting for a runner that never comes wait up
to a day, so switch it off before taking the machines down.

Try them from any branch: Actions → CI → Run workflow (the "self-hosted" box is ticked).

Rebuild a machine (new tools, a broken state): `ops/runners/teardown.sh linux`, then `ops/runners/create.sh linux`.
New tool versions: the pinned URLs and SHA-256 hashes at the top of the setup scripts.

## Take it all down

```bash
ops/runners/teardown.sh all
```

Set `BREVDUVA_SELF_HOSTED` to `off` first. The script unregisters the runners on GitHub, deletes both servers (their
volumes go with them), the router, subnet, network and security group, and lists anything `brevduva-ci-*` left.
