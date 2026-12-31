#!/usr/bin/env bash
# Build wharfterm-bin for a release in an Arch Linux container, check that it
# installs and runs, and push it to the AUR.
#   publish.sh v0.5.0          (as root, in archlinux:base-devel)
# With AUR_SSH_PRIVATE_KEY unset the package is built and checked only.
set -euo pipefail

tag=$1
version=${tag#v}
here=$(cd "$(dirname "$0")" && pwd)
release="https://github.com/majidninja/wharfterm/releases/download/$tag"

sha=$(curl -fsSL "$release/SHA256SUMS" | awk '$2 == "wharfterm-linux-x86_64.deb" { print $1 }')
[[ "$sha" =~ ^[0-9a-f]{64}$ ]] || { echo "no checksum for the .deb in $tag" >&2; exit 1; }

# makepkg refuses to run as root.
id builder >/dev/null 2>&1 || useradd -m builder
work=$(mktemp -d)
sed -e "s/^pkgver=.*/pkgver=$version/" -e "s/^pkgrel=.*/pkgrel=1/" \
    -e "s/^sha256sums=.*/sha256sums=('$sha')/" "$here/PKGBUILD" > "$work/PKGBUILD"
chown -R builder "$work"

depends=()
# shellcheck disable=SC1091
source "$work/PKGBUILD"
pacman -S --noconfirm --needed "${depends[@]}"

su builder -c "cd '$work' && makepkg -f && makepkg --printsrcinfo > .SRCINFO"
pacman -U --noconfirm "$work"/wharfterm-bin-"$version"-1-x86_64.pkg.tar.zst
answer=$(wharfterm --version)
[ "$answer" = "wharfterm $version" ] || { echo "the installed program says: $answer" >&2; exit 1; }
echo "ok: wharfterm-bin $version builds, installs and runs"

if [ -z "${AUR_SSH_PRIVATE_KEY:-}" ]; then
  echo "::notice::wharfterm-bin $version was built and checked, but not published: the secret AUR_SSH_PRIVATE_KEY is not set."
  exit 0
fi

ssh_dir=$(mktemp -d)
printf '%s\n' "$AUR_SSH_PRIVATE_KEY" > "$ssh_dir/key"
chmod 600 "$ssh_dir/key"
# The AUR's host key (SHA256:RFzBCUItH9LZS0cKB5UE6ceAYhBD5C8GeOBip8Z11+4).
echo 'aur.archlinux.org ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEuBKrPzbawxA/k2g6NcyV5jmqwJ2s+zpgZGZ7tpLIcN' > "$ssh_dir/known_hosts"
export GIT_SSH_COMMAND="ssh -i $ssh_dir/key -o IdentitiesOnly=yes -o UserKnownHostsFile=$ssh_dir/known_hosts -o StrictHostKeyChecking=yes"

# A package that is not in the AUR yet clones as an empty repository; the
# first push makes it.
aur=$(mktemp -d)
git clone ssh://aur@aur.archlinux.org/wharfterm-bin.git "$aur"
cp "$work/PKGBUILD" "$work/.SRCINFO" "$aur/"
cd "$aur"
git add PKGBUILD .SRCINFO
if git diff --cached --quiet; then
  echo "::notice::the AUR already has wharfterm-bin $version."
  exit 0
fi
git -c user.name=majidninja -c user.email=143703501+majidninja@users.noreply.github.com \
  commit -m "wharfterm-bin $version"
git push origin HEAD:master
echo "::notice::wharfterm-bin $version pushed to the AUR."
