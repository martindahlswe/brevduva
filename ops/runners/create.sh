#!/bin/bash
# Creates the self-hosted runners' OpenStack resources (all named brevduva-ci-*), or the part named:
#   ops/runners/create.sh network   the network, subnet, router (outbound only) and security group (no inbound rules)
#   ops/runners/create.sh linux     brevduva-ci-linux, set up by linux-setup.sh
#   ops/runners/create.sh windows   brevduva-ci-win, set up by windows-setup.ps1
# Needs the openstack CLI (its clouds.yaml or OS_* settings) and gh signed in with admin rights on the repository.
# A runner's registration token is fetched here, put into the setup script's copy in a private temporary file and
# handed to the machine as its user-data: it is never printed and never saved in the repository. It expires in an hour.
# To rebuild a machine: ops/runners/teardown.sh linux (or windows), then this again.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=config.sh
. "$here/config.sh"

exists() { openstack "$1" show "$2" -f value -c id >/dev/null 2>&1; }

network() {
  exists network "$NET" || { echo "creating network $NET"; openstack network create "$NET" -f value -c id; }
  exists subnet "$SUBNET" || {
    echo "creating subnet $SUBNET ($SUBNET_CIDR)"
    dns=(); for d in "${DNS[@]}"; do dns+=(--dns-nameserver "$d"); done
    openstack subnet create "$SUBNET" --network "$NET" --subnet-range "$SUBNET_CIDR" "${dns[@]}" -f value -c id
  }
  exists router "$ROUTER" || {
    echo "creating router $ROUTER (gateway on $EXT_NET)"
    openstack router create "$ROUTER" --external-gateway "$EXT_NET" -f value -c id
    openstack router add subnet "$ROUTER" "$SUBNET"
  }
  openstack security group show "$SECGROUP" -f value -c id >/dev/null 2>&1 || {
    echo "creating security group $SECGROUP (outbound only: no inbound rules)"
    openstack security group create "$SECGROUP" --description "Brevduva CI runners: outbound only" -f value -c id
  }
}

machine() { # name image disk setup-script
  local name=$1 image=$2 disk=$3 script=$4
  if openstack server show "$name" -f value -c id >/dev/null 2>&1; then echo "$name exists"; return; fi
  local tmp; tmp="$(mktemp)"; chmod 600 "$tmp"
  local token; token="$(gh api -X POST "repos/$REPO/actions/runners/registration-token" --jq .token)"
  TOKEN="$token" perl -pe 's/__RUNNER_TOKEN__/$ENV{TOKEN}/g' "$here/$script" > "$tmp"
  token=
  if grep -q __RUNNER_TOKEN__ "$tmp" || [ "$(wc -c < "$tmp")" -gt 65000 ]; then rm -f "$tmp"; echo "the user-data is wrong"; exit 1; fi
  echo "creating server $name ($FLAVOR, $image, ${disk} GB volume deleted with it, network $NET, security group $SECGROUP)"
  openstack server create "$name" --flavor "$FLAVOR" --image "$image" --boot-from-volume "$disk" --delete-on-termination \
    --network "$NET" --security-group "$SECGROUP" --user-data "$tmp" --wait -f value -c id -c status || { rm -f "$tmp"; exit 1; }
  rm -f "$tmp"
}

case "${1:-}" in
  network) network ;;
  linux) machine "$LINUX_NAME" "$LINUX_IMAGE" "$LINUX_DISK_GB" linux-setup.sh ;;
  windows) machine "$WIN_NAME" "$WIN_IMAGE" "$WIN_DISK_GB" windows-setup.ps1 ;;
  all) network; machine "$LINUX_NAME" "$LINUX_IMAGE" "$LINUX_DISK_GB" linux-setup.sh; machine "$WIN_NAME" "$WIN_IMAGE" "$WIN_DISK_GB" windows-setup.ps1 ;;
  *) echo "usage: $0 network|linux|windows|all"; exit 2 ;;
esac
