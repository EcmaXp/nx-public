{ lib, pkgs, ... }:
let
  diskName = "ramfs";
  diskSize = "131072";
  diskDevice = "/dev/disk9";
  diskContainer = "disk10";
  diskVolume = "${diskContainer}s1";
  agent = pkgs.writeShellScript "nx-ramfs-agent" (
    ''
      disk_parent="$TMPDIR/home-link/nx-ramfs"
      disk_mountpoint="$disk_parent/ram"
      disk_name="${diskName}"
      disk_size="${diskSize}"
    ''
    + builtins.readFile ../../modules/darwin/system/ramfs.sh
  );
  recordCall = ''echo "''${0##*/} $*" >>"$fixture/calls"'';
  stubs = lib.makeBinPath [
    (pkgs.writeShellScriptBin "id" ''
      if [[ $* == "-u" && -e $fixture/root ]]; then
        echo 0
      else
        exec ${pkgs.coreutils}/bin/id "$@"
      fi
    '')
    (pkgs.writeShellScriptBin "mount" ''
      ${recordCall}
      cat "$fixture/mounts"
      if [[ -e $fixture/mount-writes-twice ]]; then
        sleep 0.1
        echo "/dev/disk7s1 on /Volumes/later (apfs, local, nodev, nosuid, journaled, noowners, mounted by fixture)"
      fi
    '')
    (pkgs.writeShellScriptBin "hdiutil" ''
      ${recordCall}
      [[ $* == "detach ${diskDevice}" ]] && exit 0
      [[ $* == "attach -nobrowse -nomount ram://${diskSize}" ]] || exit 64
      if [[ -e $fixture/hdiutil-fails ]]; then
        echo "hdiutil: attach failed - Resource temporarily unavailable" >&2
        exit 1
      fi
      printf '${diskDevice}          \t         \t\n'
    '')
    (pkgs.writeShellScriptBin "diskutil" ''
      ${recordCall}
      case "$*" in
      "erasevolume APFS ${diskName} ${diskDevice}" | "umount ${diskVolume}") ;;
      "info ${diskDevice}")
        [[ -e $fixture/no-container ]] || echo "   APFS Container:            ${diskContainer}"
        ;;
      "mount -mountPoint $mount_point ${diskVolume}")
        [[ -d $mount_point ]] || exit 1
        [[ -e $fixture/mount-does-nothing ]] || echo "$mounted_line" >>"$fixture/mounts"
        ;;
      *)
        echo "diskutil stub: unexpected arguments: $*" >&2
        exit 64
        ;;
      esac
    '')
  ];
in
pkgs.runCommand "nx-ramfs-check"
  {
    meta.platforms = lib.platforms.darwin;
  }
  ''
    export fixture=$TMPDIR/fixture
    export parent=$TMPDIR/home-link/nx-ramfs
    export mount_point=$parent/ram
    export mounted_at=$(cd "$TMPDIR" && pwd -P)/home/nx-ramfs/ram
    export mounted_line="${diskDevice}s1 on $mounted_at (apfs, local, nodev, nosuid, journaled, noowners, mounted by fixture)"
    export PATH=${stubs}:$PATH
    mkdir "$TMPDIR/home"
    ln -s home "$TMPDIR/home-link"

    arrange() {
      rm -rf "$fixture" "$parent" "$TMPDIR/elsewhere"
      mkdir "$fixture"
      touch "$fixture/calls"
      {
        echo "/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)"
        echo "/dev/disk8s1 on $mounted_at-neighbour (apfs, local, nodev, nosuid, journaled, noowners, mounted by fixture)"
      } >"$fixture/mounts"
    }

    fails() {
      echo "FAIL ''${sentence//_/ }: $*" >&2
      cat "$TMPDIR/output" >&2
      exit 1
    }

    exits() {
      local expected=$1 status=0
      shift
      "$@" >"$TMPDIR/output" 2>&1 || status=$?
      [[ $status == "$expected" ]] || fails "exit $status, expected $expected"
    }

    hdiutil_was_not_called() {
      ! grep -q '^hdiutil' "$fixture/calls" || fails "hdiutil was called"
    }

    a_failed_hdiutil_leaves_no_mount_point_and_exits_non_zero() {
      arrange
      touch "$fixture/hdiutil-fails"
      exits 1 ${agent}
      [[ ! -e $mount_point ]] || fails "the mount point was left behind"
    }

    an_existing_directory_with_files_is_not_taken_for_a_mounted_disk() {
      arrange
      mkdir -p "$mount_point"
      touch "$mount_point/kept"
      exits 1 ${agent}
      grep -qF "ramfs: $mount_point exists and is not a mounted ram disk" "$TMPDIR/output" || fails "the reason was not printed"
      [[ -e $mount_point/kept ]] || fails "the directory was emptied"
      hdiutil_was_not_called
    }

    a_mounted_disk_is_left_alone() {
      arrange
      mkdir -p "$mount_point"
      echo "$mounted_line" >>"$fixture/mounts"
      exits 0 ${agent}
      hdiutil_was_not_called
    }

    a_mount_table_printed_in_two_writes_still_counts_as_mounted() {
      arrange
      mkdir -p "$mount_point"
      echo "$mounted_line" >>"$fixture/mounts"
      touch "$fixture/mount-writes-twice"
      exits 0 ${agent}
      hdiutil_was_not_called
    }

    a_fresh_mount_ends_private_to_its_owner() {
      arrange
      exits 0 ${agent}
      grep -qxF "$mounted_line" "$fixture/mounts" || fails "nothing was mounted"
      [[ $(stat -c %a "$mount_point") == 700 ]] || fails "mode is $(stat -c %a "$mount_point")"
    }

    the_disk_is_mounted_under_a_parent_only_its_owner_can_enter() {
      arrange
      exits 0 ${agent}
      [[ $(stat -c %a "$parent") == 700 ]] || fails "the parent's mode is $(stat -c %a "$parent")"
      grep -qxF "$mounted_line" "$fixture/mounts" || fails "nothing was mounted at $mounted_at"
    }

    a_parent_left_open_is_closed_even_when_the_disk_is_mounted() {
      arrange
      mkdir -p "$mount_point"
      chmod 755 "$parent"
      echo "$mounted_line" >>"$fixture/mounts"
      exits 0 ${agent}
      [[ $(stat -c %a "$parent") == 700 ]] || fails "the parent's mode is $(stat -c %a "$parent")"
      hdiutil_was_not_called
    }

    a_parent_that_is_a_link_is_refused_before_a_disk_is_attached() {
      arrange
      mkdir "$TMPDIR/elsewhere"
      ln -s "$TMPDIR/elsewhere" "$parent"
      exits 1 ${agent}
      grep -qF "ramfs: $parent is not a folder that this user owns" "$TMPDIR/output" || fails "the reason was not printed"
      [[ ! -e $TMPDIR/elsewhere/ram ]] || fails "a mount point was made behind the link"
      hdiutil_was_not_called
    }

    running_as_root_is_refused_before_anything_is_made() {
      arrange
      touch "$fixture/root"
      exits 1 ${agent}
      grep -qF "ramfs: refusing to run as root" "$TMPDIR/output" || fails "the reason was not printed"
      [[ ! -e $parent ]] || fails "the parent was made"
      hdiutil_was_not_called
    }

    an_empty_home_is_refused_before_anything_is_made() {
      arrange
      exits 1 env HOME= ${agent}
      grep -qF "ramfs: HOME is not set" "$TMPDIR/output" || fails "the reason was not printed"
      [[ ! -e $parent ]] || fails "the parent was made"
      hdiutil_was_not_called
    }

    a_mount_that_reports_success_but_mounts_nothing_fails_and_detaches() {
      arrange
      touch "$fixture/mount-does-nothing"
      exits 1 ${agent}
      grep -qF "ramfs: diskutil did not mount ${diskVolume} at $mounted_at" "$TMPDIR/output" || fails "the reason was not printed"
      grep -qxF "hdiutil detach ${diskDevice}" "$fixture/calls" || fails "the disk was not detached"
      [[ ! -e $mount_point ]] || fails "the mount point was left behind"
    }

    a_disk_without_an_apfs_container_fails_and_detaches() {
      arrange
      touch "$fixture/no-container"
      exits 1 ${agent}
      grep -qF "ramfs: no APFS container on ${diskDevice}" "$TMPDIR/output" || fails "the reason was not printed"
      grep -qxF "hdiutil detach ${diskDevice}" "$fixture/calls" || fails "the disk was not detached"
      ! grep -q '^diskutil mount' "$fixture/calls" || fails "diskutil mount was called"
    }

    for sentence in \
      a_mount_that_reports_success_but_mounts_nothing_fails_and_detaches \
      a_disk_without_an_apfs_container_fails_and_detaches \
      running_as_root_is_refused_before_anything_is_made \
      an_empty_home_is_refused_before_anything_is_made \
      a_failed_hdiutil_leaves_no_mount_point_and_exits_non_zero \
      an_existing_directory_with_files_is_not_taken_for_a_mounted_disk \
      a_mounted_disk_is_left_alone \
      a_mount_table_printed_in_two_writes_still_counts_as_mounted \
      a_fresh_mount_ends_private_to_its_owner \
      the_disk_is_mounted_under_a_parent_only_its_owner_can_enter \
      a_parent_left_open_is_closed_even_when_the_disk_is_mounted \
      a_parent_that_is_a_link_is_refused_before_a_disk_is_attached; do
      "$sentence"
      echo "ok ''${sentence//_/ }"
    done

    touch "$out"
  ''
