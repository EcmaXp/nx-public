set -euo pipefail

if [[ $(id -u) == 0 ]]; then
  echo "ramfs: refusing to run as root: the disk belongs to the login user" >&2
  exit 1
fi
if [[ -z ${HOME:-} ]]; then
  echo "ramfs: HOME is not set" >&2
  exit 1
fi

mkdir -p "$disk_parent" || true
if [[ -L $disk_parent || ! -d $disk_parent || ! -O $disk_parent ]]; then
  echo "ramfs: $disk_parent is not a folder that this user owns" >&2
  exit 1
fi
chmod 700 "$disk_parent"
mounted_at="$(cd "$disk_parent" && pwd -P)/${disk_mountpoint##*/}"

is_mounted() { [[ $(mount) == *" on $mounted_at ("* ]]; }

if is_mounted; then
  exit 0
fi

if [[ -e $disk_mountpoint || -L $disk_mountpoint ]] && ! rmdir "$disk_mountpoint"; then
  echo "ramfs: $disk_mountpoint exists and is not a mounted ram disk" >&2
  exit 1
fi

mkdir "$disk_mountpoint"
trap 'rmdir "$disk_mountpoint" 2>/dev/null || true' ERR

disk_dev=$(hdiutil attach -nobrowse -nomount "ram://$disk_size" | awk '{print $1}')

diskutil erasevolume APFS "$disk_name" "$disk_dev"
container=$(diskutil info "$disk_dev" | awk '$1 == "APFS" && $2 == "Container:" { print $3 }')
abandon() {
  echo "ramfs: $1" >&2
  hdiutil detach "$disk_dev" || true
  rmdir "$disk_mountpoint" 2>/dev/null || true
  exit 1
}
if [[ -z $container ]]; then
  abandon "no APFS container on $disk_dev"
fi
diskutil umount "${container}s1"
diskutil mount -mountPoint "$disk_mountpoint" "${container}s1"

if ! is_mounted; then
  abandon "diskutil did not mount ${container}s1 at $mounted_at"
fi
chmod 700 "$disk_mountpoint"
