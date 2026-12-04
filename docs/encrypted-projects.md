# Encrypted projects

RODE opens gocryptfs storage as a normal project through a verified FUSE mount.
Files remain encrypted in the backing directory; RODE does not implement its own
cryptographic format or convert existing plaintext folders.

## Open or create

1. Choose **File → Open encrypted project…**, or enable **Encrypted storage
   (gocryptfs)** in the normal project picker.
2. Select **This computer** or the connected **SSH host**, then browse to the
   encrypted backing folder.
3. Optionally select an empty **Mount folder**; its browser starts in the backing
   folder's parent, or at your previously selected mount folder. Blank uses RODE's
   private default. Review sandbox/access choices and choose **Continue**.
4. Enter the password in the separate dialog and choose **Unlock & open** or
   Enter. **Back** retains folder choices and clears credentials.

To create new storage, enable **Create new encrypted storage** before Continue,
then enter/confirm the password. The folder must be empty or have an existing
parent if it needs creation. Existing plaintext files are never converted or
replaced. Explorer's **Open as encrypted project…** prefills the same form.

Passwords are masked, transient and never stored in preferences, argv, environment
variables or password files. A blank password can reuse a mount already unlocked
by RODE under the same account. Cancelling an operation still requires its cleanup
to finish; a refused cleanup remains visible.

The footer shows **Encrypted · unlocked**, **Locking…** or **Unknown**. Click for
controls or hover for host/storage paths. A verified mount becomes the project
root; the optional sandbox is prepared around it. Encryption remains active if
sandboxing is unavailable and the project runs in Normal mode.

### Bookmarks

Save an unlocked project with the bookmark icon beside **Saved projects** in
Connections. It retains backing-folder, mount/tool, host and access choices,
without a password or temporary plaintext-path identity. Reopening connects to
the original host if needed and asks for the password. It opens the volume root;
saved shares restore only after unlock and project preparation.

## Lock and exit

Use **Close & lock**, **File → Close project**, or the footer's **Stop project
tools & lock**. Save or explicitly discard edits first. RODE stops temporary work
and waits for file operations and owned cleanup before a normal unmount.

| Retained work | Before locking |
| --- | --- |
| Idle Auto agent | RODE stops it automatically |
| Running/held Auto agent | Finish or explicitly end it |
| Agent set to On | Agent chat → Running → End |
| Persistent terminal/allocation or another program using the mount | End/release it explicitly |
| Other RODE view or independent sandbox reference | Release it before verified locking |

Verified locking requires a normal unmount. Busy or unverifiable references keep
the unlocked/unknown state and report what blocked closure.
Host restrictions on inspecting mount tables can prevent verification too.

Successful project close returns to Welcome. SSH stays connected when only the
project closes; **Disconnect** releases it only after required unmount succeeds.
A refused lock preserves the project/connection for recovery. Another window's
live lease remains that window's responsibility.

## If locking is interrupted

Crashes, forced kills and network loss cannot guarantee a lock. A busy mount can
remain serving its jobs. Reconnect to the original SSH host if necessary, then use
**Encrypted · unknown → Verify & lock**, Close project or Quit to request fresh
verification without reopening or requiring the password.

**Unlock again…** explicitly restores project access. **Encryption tools and
recovery → Lock existing mount** manages interrupted storage without an active
project record. Outside RODE, normal `fusermount3 -u MOUNTPOINT` (or `fusermount -u`)
can unmount after all users stop. Do not remove coordination locks or files to
bypass a refusal.

## Requirements and storage

The storage host needs Linux, installed gocryptfs, working FUSE (`/dev/fuse` plus
mount permission), and fusermount3/fusermount for locking. Standard forward-mode
storage with `gocryptfs.conf` is supported. RODE installs no tools or privileges;
SSH uses the matching native helper without a Python prerequisite.

Default mounts live under the host's [private temporary root](sandbox.md#private-temporary-storage):
`~/.cache/rode/tmp/vaults-HOST_HASH/VAULT_HASH/plain`. This is a FUSE view, not a
plaintext disk copy. Coordination stays private there even with a custom mount
folder; other vaults are not added as sandbox grants.

A custom folder must be owned by you, empty and separate from the backing store;
neither can contain the other. New paths need an existing parent. Symlinks,
nonempty folders and files are refused. The underlying empty mountpoint stays
owner-readable/searchable but read-only while locked, preventing late plaintext
writes. RODE prepares it for reuse without manual permission repair.

An already unlocked volume is identified by its backing store. Lock before
choosing a different mount location. `RODE_VAULT_DIR` can explicitly select a
private coordination root on the host; all views/helpers must agree on it. Lock
volumes before changing that root or updating a coordinator. Existing mounts are
not moved by an upgrade.

Encryption protects files inside the backing store at rest. Preferences, exported
files, external caches/history, memory and swap have their own policies. Keep
backups including `gocryptfs.conf`; password/key recovery belongs to gocryptfs.
Encrypted buffers/drafts are excluded from desktop [crash checkpoints](configuration.md#crash-recovery),
so save them explicitly.
