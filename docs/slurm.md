# Slurm allocations

Open **Project tools → Slurm**, next to **Debugger**, or use **Slurm: Manage allocations** in the command palette. This panel manages resources separately from the terminals, notebooks and debugger steps using them. A machine without Slurm can use all ordinary terminal features.

## Queue overview

The overview shows running and queued jobs visible to your account, plus CPU and
GPU slots reserved and available. Pending array tasks count individually.
Expand **Partitions** for a breakdown; partitions may share nodes and pending
jobs, so their figures should not be added together. GPU slots are scheduler
resources (possibly MIG instances), rather than live GPU utilization. Available
capacity excludes drained nodes and disabled partitions, and does not predict when a request will start.

The overview updates every 30 seconds while Slurm is visible. **Refresh** updates
it immediately along with your allocations. Cluster permissions limit visibility;
unavailable statistics are marked explicitly, and failed refreshes retain the
previous figures with a warning. Overview failures do not disable allocation controls.

## Create and use an allocation

1. Connect to the cluster's login host and open a project folder available on its compute nodes.
2. In **Slurm**, click **New allocation**. Set **CPUs per node**, **GPUs (total)**, memory and time, then click **Create allocation**. Defaults are **1 CPU per node, 1 GPU, 2 hours, 80 GB per node**. Bare time values mean hours; `2:30` means two hours and thirty minutes. Full `HH:MM:SS` and `D-HH:MM:SS` notation also work. Bare memory values mean GB; explicit Slurm units such as `80000M` work too. Advanced options include partition, account, QoS, reservation, nodes, constraints and GRES. A custom GRES request disables the total GPU field; **Use GPU total** clears that override. Zero GPUs with no GRES requests CPU-only resources. Submitted resource settings are saved per host/project.
3. The allocation shows **Queued**, then a **✓ Running** badge and highlighted border when granted. Its scheduler log shows progress. If an allocation created in this window takes more than ten seconds to become ready, RODE shows a notification, even if you have switched away from Slurm. No interactive shell or compute step is held while idle.
4. In a terminal, open **New terminal**, choose the running job as the execution target, then select **Sandboxed** or **Outside sandbox**. This creates a new shell step; it does not move or restart an existing shell. In a notebook, open **Kernel settings → Execution target**; in the debugger use **Execution target**. **Project host** is the default. Pending jobs are visible but disabled. Ordinary running jobs created outside RODE can also be selected; arrays and heterogeneous jobs are not execution targets in this version.
5. Use **Cancel allocation** in Slurm when finished. Confirming releases the allocation and its steps, including shells, kernels and debugging work using it.

Allocation cards show CPU and GPU totals together, marked as requested or
allocated. GPU requests come from Slurm's explicit request fields, including
per-node GRES. If GPU accounting is unavailable, the card shows requested GPUs
and the summary marks the actual count as unknown. Time, memory and node details
appear below; hover over that line to inspect the raw scheduler accounting.
The allocation name heads each card. Actions sit to the right when space allows
and move below the details in narrow views.

**Keep after disconnect** is off by default. An allocation stays active while a RODE allocation view is connected or a terminal, notebook kernel, debugger or model server is using it, including consumers in another window or project on the same host. Enable this setting to retain an unused allocation after closing RODE or losing SSH. Consumer persistence is separate: terminal **Persist**, notebook **Persist kernel** and debugger **Persist debugger** keep their work running after disconnect, and that running work also retains its allocation. Completed runtime output does not retain resources. Explicit cancellation or Slurm expiry still ends the allocation and its steps, regardless of these settings.

Terminal steps use `srun --jobid=… --overlap --pty`; notebook, debugger and model steps use noninteractive `srun --jobid=… --overlap`. They share the allocation's resources, including GPU memory. Slurm supplies job identity and device visibility; RODE does not synthesize these from queue output. For example, inspect a terminal step with:

```sh
printf 'Job: %s\nStep GPUs: %s\nVisible: %s\n' \
    "$SLURM_JOB_ID" "$SLURM_STEP_GPUS" "$CUDA_VISIBLE_DEVICES"
```

The native service and allocation owner stay on the login host; consumers run on one compute node. The owner runs `salloc … sleep infinity`, without an idle shell or instructions embedded in its process arguments. Readiness is shown in the Slurm panel and scheduler log. Site time limits and logout policies remain authoritative. The project and helper must be available on that node. Manual `salloc` and `srun` workflows remain available in ordinary terminals.

## Model servers

Open **Project tools → Model servers** to run inference directly on the project
host or inside an allocation. A running allocation card also offers
**Start model server…**, with that allocation preselected. See
[model server setup](model-servers.md) for CPU/GPU selection, profiles and lifetime.

## Counts and release

The manager lists your current host's allocations: job ID/name/state, nodes, elapsed/time remaining, and GPU resources reported by `squeue`. The total includes allocated jobs; pending jobs show **requested** GPUs separately. Typed and generic GPU TRES are not double-counted. Unknown GPU counts remain explicitly unknown. These are allocation counts, independent of the [monitor's physical GPU utilization](project-tools.md#host-monitor).

Query failures show an error and mark affected allocation logs as **Scheduler status
unavailable**. An allocation absent from a successful query is shown as **Not present
in the latest scheduler query**, rather than still waiting for its initial status.

Allocations created by RODE keep a **Cancel allocation** button even when scheduler
status is unavailable. Confirming cancels the reservation and stops its work.

**Cancel allocation** opens a confirmation naming the exact job. Confirming requests cancellation of the **selected job/allocation and its steps**, including work launched outside RODE. Jobs created outside RODE require a fresh ownership query and are cancelled only by your UID and an exact listed allocation ID. Step IDs, ranges, arbitrary flags, and other users' jobs are not accepted. Array and heterogeneous rows show an additional scope warning: Slurm may affect other unsplit array elements, and cancelling heterogeneous component zero cancels the whole job; pending component cancellation may be refused. These follow [Slurm cancellation semantics](https://slurm.schedmd.com/scancel.html). GPU release may take time while Slurm cleans up the job; refresh to observe its disappearance.

Ending a terminal session or stopping a kernel/debugger ends only that step. The allocation stays available while its owner remains attached or another consumer is running. With **Keep after disconnect** off, it is released once no allocation views or running consumers remain. RODE does not automatically cancel jobs created outside RODE. Explicit release can affect those jobs only after the same confirmation and ownership checks.

## Executables and sandbox

Advanced allocation settings select installed `salloc` and `srun` programs or site wrappers. **Scheduler commands → Slurm executable paths / wrappers** selects `squeue`, `scancel` and `sinfo` (capacity overview); **Save Slurm settings** persists those paths. Values are executable paths, not shell command lines; a wrapper can load your site's modules/environment first. Nothing installs Slurm or allocates resources before an explicit request.

Allocation management (`salloc`, `squeue`, `sinfo` and `scancel`) uses normal permissions on the project host, usually the cluster's login host. The allocation form has no sandbox choice. Reserving resources does not select the policy for work using them.

Each terminal step uses **Sandboxed** or **Outside sandbox** as selected in **New terminal**. Notebooks select the same modes under **Kernel settings → Execution mode**; debugger steps use the project sandbox policy. Compute steps reapply their captured policy because scheduler execution does not inherit the login host's mount namespace. Compute nodes must provide the selected sandbox support and granted paths; a failed sandboxed launch never retries outside the sandbox. The selected Python environment is inherited, but no activation keystrokes are sent while allocation is pending. Shell startup files can still adjust that environment.

For sandboxed workloads, GPU devices need explicit **Device access** grants in the project sandbox rules; driver libraries and site authentication/configuration may need additional read-only paths. See [Device access](sandbox.md#device-access). Device paths are evaluated on each execution host and skipped when absent. The default bwrap sandbox creates a private `/dev` and exposes `/sys` read-only for hardware metadata. GPU devices still require explicit grants. GPU tools such as `nvidia-smi` and CUDA may fail unless the required devices and driver paths are accessible. **Outside sandbox** uses the host's existing permissions; it cannot fix missing drivers, device permissions or scheduler GPU assignments.

If a terminal can use CUDA but a notebook cannot, check the notebook's own
**Execution mode** and whether the default read-only `/sys` grant was hidden.
NVIDIA CUDA initialization can need it even when `nvidia-smi` works. Apply any grant
changes and restart the kernel; existing kernels retain their captured sandbox.

Terminal, notebook and debugger steps verify the selected job ID and the shared native helper's architecture, owner, permissions and digest on the compute node before execution. The `~/.rode-host/host-<digest>` path, project and granted tools must be shared with the compute node. Local compute shells and runtimes use a headless `rode-sessiond-static` or `rode-sessiond` beside the editor, or the executable selected by `RODE_SESSION_HELPER`. That path must also be shared with compute nodes; a desktop GUI executable is not a compute helper. Include the helper path in a read-only grant if the active policy hides its location. The shared helper must be owned by the current user or root and must not be writable by group or others. Per-node helper staging is not implemented. Missing or mismatched helpers fail explicitly; RODE never substitutes a login-node shell or kernel. The captured sandbox is reapplied on compute before resolving the interpreter. Jupyter still requires its Python environment and packages on the compute host.

Your allocation polling runs at five-second intervals while Slurm, the allocation form, the debugger or a Slurm terminal is visible, while **New terminal** is open, while an open notebook uses Slurm, or while an allocation created in this window is waiting to become ready. **Refresh** in Slurm and the notebook/debugger target controls request a fresh snapshot. Hiding Slurm stops panel-only polling and preserves allocation leases. Merely listing another window's jobs does not attach to their owners or extend their lifetime; **Open scheduler log** explicitly attaches a progress view and enables lifetime changes for that allocation. Allocation owners remain attached across project-folder changes on the same host. Changing hosts, disconnecting or quitting drops those views; active consumers and **Keep after disconnect** determine whether the allocation remains. Persistent allocations that retain an encrypted project must be released before locking it.

RODE uses [`squeue`](https://slurm.schedmd.com/squeue.html) for jobs and
[`sinfo`](https://slurm.schedmd.com/sinfo.html) for capacity on the selected cluster.
Your allocation list and cancellation requests are scoped to your user ID; the
overview counts all jobs the scheduler permits you to see. Inherited `SCANCEL_*`,
`SQUEUE_*`, `SINFO_*` and `SLURM_CLUSTERS` overrides are removed so the displayed
scope matches the executed commands.
