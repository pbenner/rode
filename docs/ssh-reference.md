# SSH compatibility and setup

Use [Remote connections](remote.md) for the normal workflow. This reference covers
client configuration, native helpers and X11 forwarding.

## Client compatibility

The embedded Rust client supports common `Host` patterns, negation, `Include`,
`HostName`, user/port, multiple identity files, identity agents, known-hosts files,
`HostKeyAlias`, ProxyJump, batch mode, environment forwarding and public-key,
password or keyboard-interactive authentication. Explicit connection fields win
over configuration. Jump hosts use native channels without another client process.

Choose **OpenSSH** or `--ssh-backend openssh` for `Match`, `ProxyCommand`, host
certificates/CA policies, custom algorithms, arbitrary port forwarding or other
unsupported settings. Unsupported configuration reports an error; RODE does not
silently change clients. The choice is saved per profile.

### Host keys and credentials

Unknown host keys require confirmation unless the SSH configuration explicitly
accepts new keys. Changed/revoked keys are rejected, including with
`StrictHostKeyChecking no`. Hashed known-hosts entries are supported. When several
key types are offered, the Rust client prefers already recorded types and still
requires the selected key to match exactly.

Passwords, key passphrases and MFA open a transient **SSH authentication** dialog
for either client. Secret responses are masked and never saved in profiles.
User certificates need a matching identity file and adjacent
`-cert.pub`, or an SSH agent. Each jump host verifies/authenticates independently.

For remote Git using your desktop agent, set `ForwardAgent yes` for that host,
reconnect RODE and open a new terminal. In Normal mode, `ssh-add -l` should list
forwarded identities. Existing persistent shells keep their original environment.
Forwarding is off unless enabled and remains subject to agent restrictions.

### Kerberos

On Linux, `GSSAPIAuthentication yes` uses an existing ticket through the system
GSSAPI runtime. Obtain/renew it through your normal login or `kinit`; RODE neither
runs `kinit` nor stores a Kerberos password. The library is loaded on demand, so
key/password SSH does not require Kerberos libraries or headers.

Missing libraries or expired tickets can fall back to other enabled methods.
Kerberos-only login fails if no usable ticket exists. `KRB5CCNAME` and
`KRB5_CONFIG` remain effective. Use the actual service hostname in `HostName`;
Kerberos realm/hostname handling is separate from known-hosts aliases.

Delegation requires **GSSAPIDelegateCredentials yes**, a delegatable ticket and
server permission. It is separate from SSH agent forwarding. The Rust client
does not implement GSSAPI-authenticated key exchange; select OpenSSH if required.

## Host-service backends

All SSH backends use the native Rust `rode-sessiond` helper for host operations.
The host needs Linux x86_64 or aarch64, a POSIX shell and common GNU-compatible
utilities: `uname`, `id`, `stat`, `sha256sum`, `wc`, `head`, `mktemp`, `ln`, `chmod`,
`cut`, `mkdir`, `rm`, `rmdir` and `readlink -f` for installed-helper discovery.
General operations need no remote Python, compiler or GUI libraries. Python and
other language tools retain their feature-specific requirements.

Normally RODE looks for a compatible installed helper in the remote noninteractive
PATH, `~/.cargo/bin`, `~/.local/bin`, `/usr/local/bin` and `/usr/bin`. If none is
compatible, it can deploy a verified desktop-supplied binary. It never overwrites
the installed package or implicitly downloads/builds a helper.

Set **Remote helper** in the profile or use a literal absolute/`~/` path:

```sh
rode --ssh workstation --remote-helper '~/.cargo/bin/rode-sessiond'
```

An explicit missing, unsafe or incompatible path fails without replacement or
fallback. A compatible preinstalled helper avoids needing a desktop binary for
that remote architecture.

### Deployment fallback

`cargo xtask install` and Debian packages supply a static Linux helper. Plain
Cargo installation builds against the build host's libc, which may be too new
for an older server. Use `cargo xtask build-helper` for a verified static helper;
cross-architecture builds need the appropriate toolchain.

Desktop `RODE_HOST_HELPER` selects a helper file or a directory containing
`<architecture>/rode-sessiond`; it takes precedence over `RODE_SESSION_HELPER`.
These overrides bypass automatic remote discovery. A profile's explicit Remote
helper path takes precedence over both. Without overrides, packaged
`host-helpers/<architecture>/rode-sessiond` and matching local build/sibling
artifacts provide deployment candidates.

Helpers are verified and published in `~/.rode-host/host-<sha256>` on the remote
host. The cache must be private, writable by its owner and executable. No root
access is required. Unsafe paths, a `noexec` home, incompatible libc or a damaged
cache produce errors; suspect cache entries are preserved rather than silently
replaced. Keep generations referenced by running jobs.

### Compatibility and upgrades

`rode-sessiond --host-info` reports versions, required capabilities and executable
identity. Package versions alone do not establish compatibility; helper API,
host/session protocols and required features must match. Discovery and the live
handshake check this before operations.

A discovered installation is copied on-host into the verified cache, so updating
its package does not replace a live connection's executable. Reconnect to discover
an update. Already running agents, terminals and runtime services keep their code
and captured policy until ended. Do not remove their helper generations early.

Lost write acknowledgements leave uncertain outcomes. Reconnect and inspect the
remote revision before repeating a save or mutation. Native failures do not retry
through another client, Python or unrestricted execution. x86_64 has local
execution coverage; architecture selection alone does not establish aarch64/site
compatibility. See [validation](validation.md#sandbox-ssh-and-mount-coverage).

## X11 applications

**Forward X11 when available** requests forwarding through either backend and
ProxyJump. The desktop needs X/XWayland, `DISPLAY` and `xauth`; the remote SSH
server needs `X11Forwarding yes` and `xauth`. Ordinary SSH remains usable if X11
is unavailable. Native Wayland forwarding is not included.

Open a new remote terminal and run an X application. The server supplies its
remote `DISPLAY` and authentication cookie; do not copy your desktop DISPLAY into
the remote shell. Clear the checkbox or use `--no-x11` to disable forwarding.

**X11 trust → SSH configuration** follows the selected client. Rust defaults to
untrusted forwarding. **Trusted (full desktop access)** explicitly allows remote
X applications to access other desktop windows/input. Reconnect and create a new
terminal after changing trust. `ForwardX11Timeout` can expire new X clients;
Rust accepts seconds, with zero meaning the connection's lifetime.

Reattaching a terminal within the same connection preserves its forwarded display.
Disconnect closes that display route even for persistent shells. After reconnect,
use a new terminal; RODE does not inject new display settings into existing shells.

Sandboxing still applies. Network-isolated shells cannot reach the display
listener, and a filesystem sandbox may need an explicit read grant for remote
`~/.Xauthority` or the file named by `XAUTHORITY`. RODE does not expose desktop
sockets/authentication automatically. Compute-node GUI programs also need the
site's own Slurm X11 support.
