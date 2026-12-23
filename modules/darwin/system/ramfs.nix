{ config, lib, ... }:
let
  diskName = "ramfs";
  diskSize = "131072"; # 64 MB
  diskParent = "$HOME/Library/Caches/nx-ramfs";
  diskMountPoint = "${diskParent}/ram";
in
lib.nx.gate config.nx.darwin.system.ramfs {
  environment.variables = {
    RAMDIR = diskMountPoint;
  };

  launchd.user.agents.nx-ramfs = {
    script = ''
      disk_parent="${diskParent}"
      disk_mountpoint="${diskMountPoint}"
      disk_name="${diskName}"
      disk_size="${diskSize}"
    ''
    + builtins.readFile ./ramfs.sh;
    serviceConfig = {
      RunAtLoad = true;
    };
  };

  system.activationScripts.postActivation.text = ''
    stale_ramfs=/Library/Caches/nx-ramfs
    if [[ -d $stale_ramfs && ! -L $stale_ramfs && $(/usr/bin/stat -f %u "$stale_ramfs") == 0 ]]; then
      if [[ $(/sbin/mount) == *" on $stale_ramfs/ram ("* ]]; then
        /usr/sbin/diskutil eject "$stale_ramfs/ram" || true
      fi
      rmdir "$stale_ramfs/ram" "$stale_ramfs" 2>/dev/null || true
    fi
  '';
}
