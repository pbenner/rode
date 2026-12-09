# Slurm allocations

Open **Project tools → Slurm**, next to **Debugger**, or use **Slurm: Manage allocations** in the command palette. This panel manages resources separately from the terminals, notebooks and debugger steps using them. A machine without Slurm can use all ordinary terminal features.

## Create and use an allocation

1. Connect to the cluster's login host and open a project folder available on its compute nodes.
2. In **Slurm**, click **New allocation**. Choose resources and click **Create allocation**. Defaults are **1 GPU, 2 hours, 80 GB**. Bare time values mean hours; `2:30` means two hours and thirty minutes. Full `HH:MM:SS` and `D-HH:MM:SS` notation also work. Bare memory values mean GB; explicit Slurm units such as `80000M` work too. Advanced options include partition, account, QoS, reservation, nodes, CPUs, constraints and GRES. A GRES override replaces the total GPU count; zero GPUs with no GRES requests CPU-only resources. Submitted resource settings are saved per host/project.
3. The allocation appears as **PENDING**, then **RUNNING** when granted. Its scheduler log shows progress. No interactive shell or compute step is held while idle.
4. In a terminal, open **New terminal**, choose the running job as the execution target, then select **Sandboxed** or **Outside sandbox**. This creates a new shell step; it does not move or restart an existing shell. In a notebook, open **Kernel settings → Execution target**; in the debugger use **Execution target**. **Project host** is the default. Pending jobs are visible but disabled. Ordinary running jobs created outside RODE can also be selected; arrays and heterogeneous jobs are not execution targets in this version.
5. Use **Cancel allocation** in Slurm when finished. Confirming releases the allocation and its steps, including shells, kernels and debugging work using it.

**Keep after disconnect** is off by default. Enable it in the form or allocation card to retain the allocation after closing RODE or losing SSH. This is independent of terminal **Persist**, notebook **Persist kernel** and debugger **Persist debugger**. To retain compute work across a disconnect, both its allocation and its consumer must persist. A persistent shell or kernel cannot keep a released or expired allocation alive. Slurm cancellation or expiry also ends RODE's allocation owner and removes its session, even with **Keep after disconnect** enabled.

Terminal steps use `srun --jobid=… --overlap --pty`; notebook, debugger and model steps use noninteractive `srun --jobid=… --overlap`. They share the allocation's resources, including GPU memory. Slurm supplies job identity and device visibility; RODE does not synthesize these from queue output. For example, inspect a terminal step with:

```sh
printf 'Job: %s\nStep GPUs: %s\nVisible: %s\n' \
    "$SLURM_JOB_ID" "$SLURM_STEP_GPUS" "$CUDA_VISIBLE_DEVICES"
```

The native service and allocation owner stay on the login host; consumers run on one compute node. The owner runs `salloc … sleep infinity`, without an idle shell or instructions embedded in its process arguments. Readiness is shown in the Slurm panel and scheduler log. Site time limits and logout policies remain authoritative. The project and helper must be available on that node. Manual `salloc` and `srun` workflows remain available in ordinary terminals.

## Model servers

A model server uses an allocation independently of shells and notebooks. Install
[Colibri](https://github.com/JustVugg/colibri) and prepare a tool-capable model with
its import tools first. The `coli` launcher, its Python modules, compiled engine
and model folder must be available on the selected execution host. A GPU profile
requires a GPU-enabled Colibri build and compatible drivers. RODE does not
download weights or install Colibri automatically.

Colibri is optional: opening RODE or Slurm does not start it. If a launch fails,
the server card shows **Failed** with setup guidance and recent diagnostics.
Use **Edit profile…** to correct its executable or model folder and start again;
**Dismiss** removes the failed record without cancelling the allocation. A missing
or stopped managed server is never replaced automatically with a cloud provider.

1. Click **Start model server…** on a running allocation card, or at the top of
   Slurm to choose an execution target. **Project host** also supports local use.
2. Enter a profile name, executable path, prepared model folder and API model ID.
   **Browse model folders…** uses the project host's folder browser. Set context
   and output tokens to limits supported by the model. **Use GPU** is enabled by
   default; disabling it explicitly selects CPU inference.
3. Click **Start server**. Profiles are saved per host/project. Readiness requires
   authenticated health and model-ID checks; startup errors and recent diagnostics
   appear in the server card's log.
4. In chat, select **Claude Code · Anthropic**, then choose the ready server in
   **Agent settings → Model server** and start a new conversation.

The native worker runs through `srun --jobid=… --overlap` and reapplies the captured
project sandbox policy on compute. It preserves Slurm's GPU visibility; it does
not assign a physical GPU number. For sandboxed inference, grant the model,
Colibri installation, driver libraries and required device paths. Launch failure
never retries on the login host or outside the sandbox.

Inference stays on compute; the agent and its file/command tools stay on the
project host. A framed relay over the scheduler step connects private loopback
endpoints, so compute-node SSH, externally bound HTTP ports and manual tunnels
are unnecessary. A generated capability protects each server and is passed
privately to its agent consumers, never stored in saved profiles.

**Keep server after disconnect** is off by default. A server also remains alive
while a native agent is using it. To retain inference across disconnection, keep
its Slurm allocation alive too. Persistent servers can be found again in Slurm
or **Sessions**; attach their log from the original project and sandbox policy.
If its log connection is lost, **Reconnect log** reattaches to the existing server.
**Stop server** ends only the model step, leaving its allocation available.
Cancelling or expiring the allocation ends its inference work as well.

## Counts and release

The manager lists your current host's allocations: job ID/name/state, nodes, elapsed/time remaining, and GPU resources reported by `squeue`. The total includes allocated jobs; pending jobs show **requested** GPUs separately. Typed and generic GPU TRES are not double-counted. Unknown GPU counts remain explicitly unknown. These are allocation counts, independent of the [monitor's physical GPU utilization](project-tools.md#host-monitor).

Query failures show an error and mark affected allocation logs as **Scheduler status
unavailable**. An allocation absent from a successful query is shown as **Not present
in the latest scheduler query**, rather than still waiting for its initial status.

Allocations created by RODE keep a **Cancel allocation** button even when scheduler
status is unavailable. Confirming cancels the reservation and stops its work.

**Cancel allocation** opens a confirmation naming the exact job. Confirming requests cancellation of the **selected job/allocation and its steps**, including work launched outside RODE. Jobs created outside RODE require a fresh ownership query and are cancelled only by your UID and an exact listed allocation ID. Step IDs, ranges, arbitrary flags, and other users' jobs are not accepted. Array and heterogeneous rows show an additional scope warning: Slurm may affect other unsplit array elements, and cancelling heterogeneous component zero cancels the whole job; pending component cancellation may be refused. These follow [Slurm cancellation semantics](https://slurm.schedmd.com/scancel.html). GPU release may take time while Slurm cleans up the job; refresh to observe its disappearance.

Closing a terminal or stopping a kernel/debugger ends only its step. The allocation stays available while its owner remains attached to this host connection. **Keep after disconnect** controls whether the owner survives closing RODE or losing the connection. RODE does not automatically cancel jobs created outside RODE. Explicit release can affect those jobs only after the same confirmation and ownership checks.

## Executables and sandbox

Advanced allocation settings select installed `salloc` and `srun` programs or site wrappers. **Scheduler commands → Slurm executable paths / wrappers** selects `squeue` and `scancel`; **Save Slurm settings** persists those paths. Values are executable paths, not shell command lines; a wrapper can load your site's modules/environment first. Nothing installs Slurm or allocates resources before an explicit request.

Allocation management (`salloc`, `squeue` and `scancel`) uses normal permissions on the project host, usually the cluster's login host. The allocation form has no sandbox choice. Reserving resources does not select the policy for work using them.

Each terminal step uses **Sandboxed** or **Outside sandbox** as selected in **New terminal**. Notebooks select the same modes under **Kernel settings → Execution mode**; debugger steps use the project sandbox policy. Compute steps reapply their captured policy because scheduler execution does not inherit the login host's mount namespace. Compute nodes must provide the selected sandbox support and granted paths; a failed sandboxed launch never retries outside the sandbox. The selected Python environment is inherited, but no activation keystrokes are sent while allocation is pending. Shell startup files can still adjust that environment.

For sandboxed workloads, GPU devices need explicit **Device access** grants in the project sandbox rules; driver libraries and site authentication/configuration may need additional read-only paths. See [Device access](sandbox.md#device-access). Device paths are evaluated on each execution host and skipped when absent. The default bwrap sandbox creates a private `/dev` and exposes `/sys` read-only for hardware metadata. GPU devices still require explicit grants. GPU tools such as `nvidia-smi` and CUDA may fail unless the required devices and driver paths are accessible. **Outside sandbox** uses the host's existing permissions; it cannot fix missing drivers, device permissions or scheduler GPU assignments.

If a terminal can use CUDA but a notebook cannot, check the notebook's own
**Execution mode** and whether the default read-only `/sys` grant was hidden.
NVIDIA CUDA initialization can need it even when `nvidia-smi` works. Apply any grant
changes and restart the kernel; existing kernels retain their captured sandbox.

Terminal, notebook and debugger steps verify the selected job ID and the shared native helper's architecture, owner, permissions and digest on the compute node before execution. The `~/.rode-host/host-<digest>` path, project and granted tools must be shared with the compute node. Local compute shells and runtimes use a headless `rode-sessiond-static` or `rode-sessiond` beside the editor, or the executable selected by `RODE_SESSION_HELPER`. That path must also be shared with compute nodes; a desktop GUI executable is not a compute helper. Include the helper path in a read-only grant if the active policy hides its location. The shared helper must be owned by the current user or root and must not be writable by group or others. Per-node helper staging is not implemented. Missing or mismatched helpers fail explicitly; RODE never substitutes a login-node shell or kernel. The captured sandbox is reapplied on compute before resolving the interpreter. Jupyter still requires its Python environment and packages on the compute host.

Queue polling runs at five-second intervals while Slurm, the allocation form, the debugger or a Slurm terminal is visible, while **New terminal** is open, or while an open notebook uses Slurm. **Refresh** in Slurm and the notebook/debugger target controls request a fresh snapshot. Hiding Slurm stops panel-only polling and preserves allocation leases. Merely listing another window's jobs does not attach to their owners or extend their lifetime; **Open scheduler log** explicitly attaches a progress view and enables lifetime changes for that allocation. Allocation owners remain attached across project-folder changes on the same host. Changing hosts, disconnecting or quitting drops their attachments according to **Keep after disconnect**. Persistent allocations that retain an encrypted project must be released before locking it.

The implementation uses [`squeue`](https://slurm.schedmd.com/squeue.html) with `--local --user <uid> --Format` and `tres-alloc`, and `scancel --user <uid> -- <job-id>`. It requires a Slurm version supporting these fields/options. Inherited `SCANCEL_*`, `SQUEUE_*`, and `SLURM_CLUSTERS` overrides are removed to keep cancellation scoped as displayed. Queue parsing, ownership checks and cancellation arguments are covered by deterministic local/SSH-peer fixtures; a real Slurm controller/GPU allocation was not available for validation.
