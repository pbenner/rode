# Encrypted projects

RODE uses an installed **gocryptfs** on the project host to present an encrypted folder as a normal editable project. Backing files and names stay encrypted as writes occur; opening unlocks a FUSE view rather than copying the project into a plaintext directory. No crypto algorithm or disk format is implemented by RODE.

## Open or create

1. Choose **File → Open project folder…** and enable **Encrypted storage (gocryptfs)**. **Open encrypted project…** in the menu or command palette opens the same dialog with encryption already selected.
2. Choose **This computer** or **SSH host** for the storage location. Authenticate SSH first for remote storage; the existing connection carries passwords and file operations.
3. Select the encrypted storage folder in the shared browser, or enter an absolute or `~/` path and use **Browse**. Optionally choose a **Mount folder** with its **Browse…** button and **Use this folder**. Leave it blank for RODE's private temporary folder. Choose the sandbox backend, presets and access rules, then **Continue**. Enter the password in the separate unlock dialog and choose **Unlock & open** or press **Enter** in a password field. The selected sandbox is prepared around the decrypted root only after the mount is verified. Executable overrides are under **Encryption tools and recovery**; the usual gocryptfs and automatic unmount defaults need no configuration.
4. To create storage, enable **Create new encrypted storage** before **Continue**, then enter and confirm the new password in the credential dialog. The selected folder must be empty, or have an existing parent if RODE needs to create it. Existing plaintext files are never converted, deleted or replaced.

You can also right-click a folder in the Explorer and choose **Open as encrypted project…**. This selects the folder on the Explorer's host and opens the form; it does not create storage or unlock anything automatically. The browser supports parent navigation, filtering, hidden folders and keyboard navigation. **Back** from the password dialog retains the folder and access choices while clearing credentials. Cancelling, changing dialogs or replacing the host also clears credentials.

Bookmark an unlocked encrypted project with the bookmark icon beside **Saved projects** in Connections. The bookmark stores the encrypted backing folder, mount/tool settings, host and sandbox choices; it never stores a password or uses the default temporary decrypted path as its identity. Opening the bookmark shows the unlock dialog directly. An SSH bookmark connects to its saved host first. Saved shared folders are restored only after the encrypted project has unlocked and its policy is ready. A bookmark opens the encrypted volume's root; changing the mount folder does not create a duplicate bookmark.

Cancelling an unlock lets the host operation finish and performs normal cleanup; normal exit waits for cleanup to finish. A refused cleanup must be resolved with **Encryption tools and recovery → Lock existing mount**, or the existing-mount management controls.

After opening, the explorer, Git, terminals, agents, language tools, notebooks and previews use the decrypted project root. **Encrypted · unlocked** appears in the bottom status bar beside the connection and project path; narrow windows show **Unlocked**. Click it to open encryption and lock controls, or hover for the storage host and encrypted/decrypted paths. During locking it shows **Locking…**; an unreachable retained lease shows **Unknown**, never a verified unlocked or locked state. The optional sandbox is prepared around the decrypted root; mount management itself runs on the host outside that sandbox. The backing store is not added as a project grant.

Existing gocryptfs forward-mode storage using its standard `gocryptfs.conf` is supported. A blank password can reuse a mount already unlocked by RODE under the same host account. RODE verifies the mount's filesystem type and unique identity before accepting it; an ordinary directory or a tool merely exiting successfully is insufficient. There is no plaintext fallback when encryption cannot start. Encryption remains active if the optional project sandbox is unavailable and the workspace uses normal mode.

## Lock and exit

Use **Close & lock** in the top header, **File → Close project**, **Project: Close project** in the command palette, or click the encrypted-project status in the footer and choose **Stop project tools & lock**. Save or explicitly discard edits first. Locking releases this window's temporary terminal attachments, stops its **Off** agent or idle **Auto** agent, notebook kernels, builds, adapters and document readers, and waits for their cleanup and file operations before requesting a normal unmount. You do not need to switch an idle agent from **Auto** to **Off**. An **Auto** agent with running or pending work must finish or be explicitly ended; agents set to **On** require **Agent chat → Running → End**. End persistent terminal jobs with **Sessions → End**. Shared or detached jobs must release the project too. RODE never force-unmounts or lazily detaches a filesystem.

Another RODE window, a running terminal/job, or an independent sandbox mount still referencing the decrypted filesystem prevents locking. A refused lock remains clearly **UNLOCKED**, keeps buffers available, and reports what must be stopped. RODE checks same-account processes' mount tables because unmounting one host path alone need not remove a sandbox's bind mount. Kernel mount IDs and parent/child propagation relationships distinguish independent references from desktop-service copies that receive the normal host unmount. Every remaining copy after unmount still prevents a verified lock. Access to the protected `/proc/PID/ns/mnt` symlinks is unnecessary. A host that also denies mount-table access can still prevent verification; the error identifies the process that could not be checked.

A successful lock closes the project's tabs and releases its previews, returning to Welcome. SSH remains connected when closing only the project. **Disconnect** runs the same guarded close and releases SSH only after verified unmount; a refused lock keeps the project and connection available. The last RODE window must lock successfully before normal exit; it cannot silently background an encrypted project with persistent jobs. Closing a view while another RODE window still holds the project releases only that view, leaving the other window responsible for locking. Lock before switching to another project/host. Opening subfolders or changing the sandbox within the same encrypted mount retains the lease. Saved SSH profiles remain available.

Crashes, forced termination and network loss cannot guarantee locking: the host helper attempts an ordinary unmount, and leaves a busy filesystem serving its jobs rather than disrupting them. If its connection ends with an unknown lock state, **Close project** or **Quit** starts fresh host verification and normal locking of the retained storage. This does not reopen the project or require its password. Click **Encrypted · unknown → Verify & lock** to retry directly. For SSH storage, reconnect to the original host first. A successful verification clears the stale lease and completes the requested close or exit; a refusal preserves buffers and the unknown state. **Unlock again…** explicitly restores file access through the standard project picker. Use **Lock existing mount** for interrupted storage without an active project record. Outside RODE, `fusermount3 -u MOUNTPOINT` (or `fusermount -u`) performs a normal unmount after users of it stop.

## Requirements and storage

Linux, gocryptfs and working FUSE access (`/dev/fuse` plus the host's mount permissions) are required where the data lives. Locking needs `fusermount3` or `fusermount`. A remote host uses RODE's matching native helper; encrypted-mount management itself does not require Python. RODE does not install filesystem tools or elevate privileges. A host without FUSE cannot use this feature; it must expose a user-managed decrypted filesystem through an independently configured workflow instead.

By default, RODE-managed mounts use the existing [private temporary root](sandbox.md#private-temporary-storage)
on the storage host: `~/.cache/rode/tmp/vaults-HOST_HASH/VAULT_HASH/plain`.
The host hash separates cluster nodes that share a home directory; the vault hash
identifies the canonical encrypted-storage path. The temporary root and
coordination directories are owner-only. Unsafe directories or an unavailable
home/hostname cause an error; RODE does not fall back to public `/tmp`.
Their contents come from FUSE, not a plaintext disk copy.

A custom **Mount folder** lives on the same host as the encrypted storage. Choose
an empty directory owned by your account, separate from the encrypted backing
folder; neither may contain the other. You may also enter a new folder path whose
parent already exists. RODE refuses symlinks, existing files and nonempty folders.
The empty mount folder remains owner-only and read-only while locked, so you can
browse and select it again without allowing late writes to leave plaintext there.
RODE makes it writable when mounting again; no manual permission changes are
needed. Folders left inaccessible by older versions become browsable when reopened
through RODE. **Use default mount folder** clears the choice. Switching the form's
host clears it too. The sandbox uses the selected
decrypted folder as its project root without requiring an extra access grant.

Coordination locks remain in RODE's private temporary root even with a custom
mount folder. An already-unlocked mount is discovered by encrypted-storage
identity, including when a new window leaves **Mount folder** blank or uses
**Lock existing mount** for recovery. Selecting a different location while the
storage is unlocked is refused; lock it first. Multiple windows continue to share
the same lease and normal-unmount checks. Encrypted bookmarks reopen through the
same verified unlock flow as the encrypted-project form.

An explicit host-side `RODE_VAULT_DIR` replaces the `vaults-HOST_HASH` coordination
root. It must be absolute, owned by this user, owner-only and not a symlink.
Every window and helper on that host must use the same value while mounts are in
use. Mount identities include this coordination location; another root's or an
older coordinator's active mount is refused. Lock open encrypted projects before changing this location or updating an
installation that uses a different mount location. Existing mounts are never
moved or silently adopted from another coordination root. SSH helpers must
advertise `private_vault_tmp` and `vault_mount_table_scan`; update the native
helper together with the editor; custom mount-folder support also requires
`vault_custom_mountpoint`. Replacing an executable does not update an
already running editor or encrypted-mount coordinator. Restart with the rebuilt
editor/helper after closing the old mount. A mount opened by the former version
can remain at `/tmp/rode-vaults-UID/VAULT_HASH/plain` until normally unmounted;
reopening it with the current version uses the private location.

Stable lock files coordinate windows; do not remove runtime directories or locks
while mounts are in use. Independent mounts or copies on other hosts are not
tracked. The underlying empty mountpoint is read-only when unmounted,
preventing late saves from writing plaintext into it. Passwords are masked,
sent only over stdin, cleared after submission/cancel, and never stored in
preferences, environment variables, command arguments or password files.
Tool launch failures and password errors do not replace the current workspace.

This protects files stored inside the encrypted root. Preferences, paths, explicitly exported files elsewhere, external tool caches/history, memory and OS swap have their own storage policies. RODE-controlled Marp preview artifacts use RAM-backed scratch when available, or the encrypted root; PDF/image processing stays in memory. Configure external tools and sandbox grants according to your storage needs. Keep backups of encrypted storage including `gocryptfs.conf`; password/key recovery is managed by gocryptfs.

See the upstream [gocryptfs manual](https://github.com/rfjakob/gocryptfs/blob/master/Documentation/MANPAGE.md) and [stable CLI protocol](https://github.com/rfjakob/gocryptfs/blob/master/Documentation/CLI_ABI.md).
