# Shared folders

Shared folders make saved files live on the other host through an SSHFS mount.
Use the [file manager](file-manager.md) for independent copies instead.

## Add and mount

1. With an SSH project open, choose **Project tools → Shared folders** or
   **Project: Shared folders** in the palette.
2. Select **Add shared folder**, then **Local folder on SSH host** or
   **SSH folder on this computer**.
3. Use **Browse…** for a source folder and an empty mount folder on the receiving
   machine. **New folder** in the mount picker can create a destination.
4. Review **Read only** (on by default), choose **Save shared folder**, then **Mount**.

Paths belong to their displayed host and accept absolute paths or `~/`. Mount
folders must be owned by you and not writable by others. Whole-home/root exports,
symlinks and special files are excluded. Up to eight recipes can be configured.

Writable sharing lets programs on the receiving machine edit the source. It
creates no offline copy, synchronization queue or cross-host file-locking scheme;
applications writing concurrently need their own coordination.

## Requirements and access

The receiving machine needs Linux, SSHFS, FUSE and `fusermount3` or `fusermount`
(`sshfs` and `fuse3` packages on Debian/Ubuntu). Host policy can prohibit FUSE even
when tools are installed; a failed mount leaves existing folders intact.

Both SSH backends reuse their authenticated connection. No additional login,
desktop SSH server or installed SFTP server is needed. Remote access uses the
current project's policy, independently of the file manager's host/access choice.
Mounting does not add sandbox grants; grant the resulting path when needed and
reopen isolated shells that cannot see a newly created mount.

## Unmounting and project changes

**Unmount** refuses a busy mount; close programs using it and retry.
**Cancel mount** stops an unfinished attempt. Hiding or detaching the Shared
folders tab leaves mounts active.

RODE automatically unshares before changing projects, sandbox policy or SSH
connections, disabling File transfers, or exiting normally. These actions wait
for cleanup; a busy mount stops the change and keeps the current workspace open.
Changing file-manager locations does not affect project shares.

Connection loss or abrupt exit tears down owned streams, so open handles can
report I/O errors. After a forced helper termination, a stale mount may need
manual `fusermount3 -u /mount/path` once its users have stopped.

## Remember sharing in a bookmark

New SSH project bookmarks include sharing recipes by default. Right-click the
small bookmark icon beside **Saved projects** to change that default, or use a
saved entry's **Include shared-folder settings** choice. **Update saved shared
folders** refreshes its recipe snapshot.

Explicitly reopening a bookmark mounts its saved folders only after the project
and SSH connection are ready. Loading the list alone mounts nothing. Failures
appear in Shared folders without automatic retries. See
[project bookmarks](extensions.md#project-bookmarks).
