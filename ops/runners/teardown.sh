#!/bin/bash
# Removes the self-hosted runners: the machines (their volumes go with them), their registrations on GitHub and, with
# "all", the network, router and security group too. Only brevduva-ci-* resources are touched.
#   ops/runners/teardown.sh linux | windows | all
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=config.sh
. "$here/config.sh"

unregister() { # runner name
  local id; id="$(gh api "repos/$REPO/actions/runners" --jq ".runners[] | select(.name == \"$1\") | .id")"
  [ -z "$id" ] || { echo "removing runner $1 from GitHub"; gh api -X DELETE "repos/$REPO/actions/runners/$id"; }
}
server() {
  unregister "$1"
  if openstack server show "$1" -f value -c id >/dev/null 2>&1; then
    echo "deleting server $1 (and its boot volume)"; openstack server delete --wait "$1"
  fi
}
network() {
  if openstack router show "$ROUTER" >/dev/null 2>&1; then
    openstack router remove subnet "$ROUTER" "$SUBNET" 2>/dev/null || true
    echo "deleting router $ROUTER"; openstack router delete "$ROUTER"
  fi
  openstack subnet show "$SUBNET" >/dev/null 2>&1 && { echo "deleting subnet $SUBNET"; openstack subnet delete "$SUBNET"; }
  openstack network show "$NET" >/dev/null 2>&1 && { echo "deleting network $NET"; openstack network delete "$NET"; }
  openstack security group show "$SECGROUP" >/dev/null 2>&1 && { echo "deleting security group $SECGROUP"; openstack security group delete "$SECGROUP"; }
  return 0
}

case "${1:-}" in
  linux) server "$LINUX_NAME" ;;
  windows) server "$WIN_NAME" ;;
  all) server "$LINUX_NAME"; server "$WIN_NAME"; network ;;
  *) echo "usage: $0 linux|windows|all"; exit 2 ;;
esac
echo "left with the brevduva-ci prefix:"
{ openstack server list -f value -c Name; openstack volume list -f value -c Name; openstack network list -f value -c Name; openstack router list -f value -c Name; openstack security group list -f value -c Name; } | grep "^$PREFIX" || echo "(nothing)"
