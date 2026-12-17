# shellcheck shell=bash
# Names and sizes of the self-hosted runners on OpenStack (Cleura Sto2). Sourced by create.sh and teardown.sh.
REPO=martindahlswe/brevduva
PREFIX=brevduva-ci
NET=$PREFIX-net
SUBNET=$PREFIX-subnet
SUBNET_CIDR=10.42.0.0/24
DNS=(185.2.152.101 185.2.152.102)
ROUTER=$PREFIX-router
EXT_NET=ext-net
SECGROUP=$PREFIX-egress
FLAVOR=b.16c32gb

LINUX_NAME=$PREFIX-linux
LINUX_IMAGE="Ubuntu 22.04 Jammy Jellyfish x86_64"
LINUX_DISK_GB=120

WIN_NAME=$PREFIX-win
WIN_IMAGE="Microsoft Windows Server Standard 2025 x86_64"
WIN_DISK_GB=150
