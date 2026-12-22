# System monitor

Open **System monitor** in the left rail or use **System: Monitor** in the palette.
No project is required. **Host** selects this computer or the connected SSH host;
check it before collecting. Later project switches keep your explicit selection.

## Start, stop and reset

Collection starts off. **Start monitoring** begins sampling and continues while
the panel is hidden or detached. **Stop monitoring** freezes the charts while
keeping their history. Merely opening the panel starts no collection.

Changing host, losing that SSH connection, disabling the extension or exiting
stops collection. Start it again explicitly. Local monitoring can continue while
a project's SSH connection reconnects.

**Reset history** clears old readings without changing the selected view, window
or Start/Stop state. It is useful after a long pause. CPU/network rates need two
new samples before values are available.

## Chart controls

| Control | Effect |
| --- | --- |
| Chart view → Scrolling | Fixed time window; new readings enter at the right |
| Window | 30 s, 1 min, 2 min (default), 5 min or 10 min |
| Chart view → Fit history | Fits the collected history into the chart |
| Sample every | 0.1–5 seconds in 0.1-second steps; default 1 second |

Hover a chart for actual sample values. Smooth curves connect measured readings;
missing data and long pauses remain gaps. A higher sampling frequency does not
make a slow host request finish sooner. Sampling changes preserve existing history.

Display and sampling choices are saved across projects and also appear under
**App settings → Host monitor**. Reset affects history, not those preferences.

## Slurm queue and resources

Choose **Slurm** beside **Host statistics** to see the selected host's scheduler.
It shows running and queued job counts, reserved and available CPU/GPU slots,
node availability and expandable partition summaries. **Your allocations** lists
your jobs, including those started outside RODE, with CPU, GPU and memory
resources, nodes or waiting reasons, and elapsed/remaining time. Queued requests
are distinguished from allocated resources.

GPU cards have an accent border and a **Your reservation** / **Your job** marker
when Slurm's local device mapping can be verified. **Your GPU processes** marks
devices with processes owned by your account, including work outside Slurm.
Charts always show the whole device's utilization; shared GPUs may include other
users' activity. RODE matches device files and stable GPU identities, rather than
assuming a job's GPU 0 is host GPU 0. If the mapping is unavailable, no reservation
highlight is guessed.

**GPU processes** shows visible compute/DRM clients with GPU, PID, owner, Slurm
job (when readable), GPU memory and process name. Your rows are highlighted;
**Only my processes** filters the list. Process data refreshes independently every
two seconds. NVIDIA uses the driver's compute-process report; AMD/Intel use
readable Linux DRM client metadata. Owner names come from the selected host's
account service, including LDAP/Active Directory accounts. Lookups are cached and
bounded; a numeric UID remains visible when its name cannot be resolved.
Missing memory or ownership data stays unavailable. The list does not invent
per-process GPU utilization from the device total, and some drivers, MIG
configurations and process permissions restrict visibility.

Device highlights and process lists apply to the selected host. Connect to the
compute node to inspect work running there; RODE does not launch monitoring steps
in other allocation nodes automatically. Slurm's configured device-file order is
queried with read-only `scontrol --details show job` and `slurmd -G`; inaccessible
configuration or shared/MIG device mappings are reported as unavailable.

Scheduler reads start with **Start monitoring**, refresh every 30 seconds, and
continue while the panel is hidden. **Refresh scheduler** updates them immediately.
The host-stat sampling slider does not change this cadence. **Stop monitoring**
keeps the last figures; changing host clears them. Failed refreshes retain the
last successful figures with a warning. A host without Slurm still supports
ordinary host monitoring.

The overview covers jobs and partitions visible to your account. Shared nodes
are counted once in overall capacity; overlapping partition figures must not be
added together. Reservations describe scheduler commitments, rather than actual
CPU/GPU utilization or a prediction of when a queued job will start.

## Available readings

The dashboard shows CPU, memory, GPUs and supporting disk, network, load and
process information. CPU compares overall usage with the busiest core; GPU charts
show utilization and VRAM occupancy. Cards adapt to the available width.

NVIDIA metrics use `nvidia-smi`; AMD/other DRM devices use available kernel
counters. Drivers/host permissions determine which readings are available.
Unsupported values are marked unavailable rather than shown as zero. Process CPU
percentages are lifetime averages from `ps`.

Monitoring reads host counters independently of the project sandbox. It does not
allocate GPUs or change project-tool access. Slurm monitoring uses `squeue` and
`sinfo` from the selected host's environment. To create or cancel reservations,
use the [Slurm project tool](slurm.md).
