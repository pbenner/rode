# SSH return tunnels

A return tunnel keeps an outbound connection from a host to a relay, allowing you
to reach that host later through the relay's listener. It forwards to the host's
existing SSH server; it does not expose RODE's session-control service.

```text
RODE desktop -> relay SSH -> relay listener -> tunnel host's loopback SSH port
                            ^ retained outbound connection from tunnel host
```

## Start a tunnel

Open **Connections → New tunnel…**. **Active Tunnels**, beneath Saved tunnels,
opens the separate running list. Without an SSH workspace, the owner is **This
computer**; otherwise it is the connected host. Check that owner before starting.

1. Enter the relay's literal hostname/IP, SSH port and username.
2. Choose a stable **Relay port** and the tunnel host's SSH port. **Relay access**
   defaults to **Localhost only**.
3. Choose credentials available on the tunnel host. Blank fields try its default
   `id_rsa`, `id_ecdsa`, then `id_ed25519` files. An explicit identity or agent
   overrides that search.
4. Start, verify the displayed relay fingerprint independently, and select
   **Trust relay key and start**.

The host must already run `sshd`. Plain private keys and persistent agent-held
keys/certificates are supported. Encrypted/hardware keys require a persistent
agent; passwords, MFA, Kerberos and relay host certificates are unsupported by
this unattended worker. It does not read SSH aliases, ProxyJump or inherited
`SSH_AUTH_SOCK`. A forwarded desktop agent may disappear after disconnect and is
unsuitable for a recovery route. RODE does not copy/provision private keys.

## Connect through it

For a tunnel started from an SSH workspace, select **Configure return route** once
connected. If your desktop uses a different relay alias/jump chain, set it under
**Active Tunnels → Return connection settings** first. Save the generated SSH
profile before leaving the direct connection.

Reconnect using that profile. It preserves the compute host's original
configuration and known-host identity, changing only the route through the relay.
Both relay and final host still require authentication and host-key verification.
**Remove tunnel route** in Connect SSH restores ordinary routing.

Automatic profile generation currently requires desktop configuration understood
by the Rust client, even if the resulting profile selects OpenSSH. The ordinary
return connection itself supports either backend.

### From another computer

For a locally started tunnel, use **Copy connection details**. On the other
computer, create a connection using:

| Field | Value |
| --- | --- |
| Host | `127.0.0.1` |
| Port | The relay listener port |
| Jump / ProxyJump | The supplied relay address or your relay alias |
| User and credentials | Your account on the tunnel host |

Verify the final host's key separately. Manually entered loopback profiles use
that host/port for known-host lookup; automatically generated return profiles
retain the original host-key identity.

## Saved setups and active tunnels

**Save configuration** retains setup fields and the trusted relay public key,
not private-key contents or passphrases. Saved setups appear in Connections.
Click one to fill the form, review it and choose **Start tunnel**. Loading a setup
starts no service or connection.

Setups belong to their original host. Reconnect there to load one; right-click
**Remove saved tunnel** to delete only the saved configuration. Running tunnels
are unaffected. **Update configuration** saves edits without changing a live
listener. To modify one, use **Copy settings**, stop the old tunnel, then start
the replacement if it needs the same port.

The active list shows relay/listener under **Tunnel**, the owning host's SSH port
under **Destination**, and the requested listener scope under **Listen on**.
The sidebar button reports connected/total counts; **(?)** means unknown status.
**Stop tunnel** closes its forwarded streams without ending unrelated jobs.

## Relay listener access

**Localhost only** is reached through SSH to the relay. **All network interfaces**
requests a listener that other devices can reach directly at the relay's address
and port. Those clients still authenticate to the tunnel host and verify its key.

Actual binding depends on the relay's forwarding policy and firewall. To honor
the selected scope, its administrator can use `GatewayPorts clientspecified`.
`GatewayPorts no` restricts requests to loopback; `yes` can force wildcard binding
even for a localhost request. RODE displays the requested scope because SSH does
not report the effective bind address. Verify listeners on the relay with
`ss -ltnp` when exposure matters.

The relay must permit remote forwarding for the outbound connection and direct
forwarding for SSH return connections. See the relay administrator for policy
changes rather than treating a rejected listener as a confirmed port conflict.

## Lifetime and failures

The host session service retains tunnels after editor exit or the last terminal
closes, and retries network failures. Existing connections through a failed tunnel
close; reconnect when it returns. Changed host keys or rejected credentials need
explicit attention. Inspect/retry through any working connection to that host;
if all routes are lost, repair may require administrative access there.

Running tunnels are memory-only and do not restart after service/node restart or
allocation expiry. Saving a configuration does not make it an autostart service.
A tunnel neither makes other jobs persistent nor extends Slurm reservations.
The service retains up to eight tunnels and 32 forwarding channels per tunnel.

Listener refusals include a relay-side port diagnostic. Choose a different
**Relay port** or stop its existing owner; leave the relay's SSH login port alone.
If the port is free, check forwarding policy, authorized-key restrictions and
firewall settings. **Copy error** copies diagnostics without executing commands.
Stop the RODE tunnel before testing the same listener with another client.

Tunnel administration runs outside the project sandbox and requires no local
`ssh` executable. After an editor/helper update, the owning service retains its
loaded code until ended; account for its retained jobs before restarting it.
