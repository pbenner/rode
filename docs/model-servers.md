# Model servers

Manage inference independently of resource reservations. Use the project host
for direct CPU/GPU inference, or select a Slurm allocation. CPU-only hosts do not
need Slurm. Agent tools continue to run on the project host.

## Setup

A model server runs independently of terminal and notebook views. Install
[Colibri](https://github.com/JustVugg/colibri) and prepare a tool-capable model with
its import tools first. The `coli` launcher, its Python modules, compiled engine
and model folder must be available on the selected execution host. A GPU profile
requires a GPU-enabled Colibri build and compatible drivers. RODE does not
download weights or install Colibri automatically.

Colibri is optional: opening RODE or Model servers does not start it. If a launch
fails, the server card shows **Failed** with setup guidance and recent diagnostics.
Use **Edit profile…** to correct its executable or model folder and start again;
**Dismiss** removes the failed record without cancelling the allocation. A missing
or stopped managed server is never replaced automatically with a cloud provider.

1. Open **Project tools → Model servers** (or **Models: Manage model servers**
   in the command palette) and click **Start model server…**. A running allocation
   card in Slurm also opens this tool with that job selected.
2. Enter a profile name, executable path, prepared model folder and API model ID.
   **Browse model folders…** uses the project host's folder browser. Set context
   and output tokens to limits supported by the model. Under **Run on**, choose
   **Project host** for direct execution or an existing Slurm allocation. Choose
   **CPU** or **GPU** under **Processor**; GPU is the default.
3. To reserve resources first, choose **Create new allocation…** in **Run on**.
   The existing allocation form preserves the model draft. After submitting, the
   model form waits for that exact allocation to reach RUNNING and selects it.
   Closing the allocation form leaves the draft unchanged.
4. Click **Start server**. Profiles are saved per host/project. Readiness requires
   authenticated health and model-ID checks; startup errors and recent diagnostics
   appear in the server card's log.
5. In chat, select **Claude Code · Anthropic**, then choose the ready server in
   **Agent settings → Model server** and start a new conversation.

For a Slurm target, the native worker runs through `srun --jobid=… --overlap`
and reapplies the captured project sandbox policy on compute. It preserves Slurm's
GPU visibility; it does not assign a physical GPU number. For sandboxed inference,
grant the model,
Colibri installation, driver libraries and required device paths. Launch failure
never retries on the login host or outside the sandbox.

For Slurm execution, inference stays on compute; the agent and its tools stay on
the project host. A framed relay over the scheduler step connects private loopback
endpoints, so compute-node SSH, externally bound HTTP ports and manual tunnels
are unnecessary. A generated capability protects each server and is passed
privately to its agent consumers, never stored in saved profiles.

**Keep server after disconnect** is off by default. A server also remains alive
while a native agent is using it. To retain inference across disconnection, keep
its Slurm allocation alive too. Persistent servers can be found again in
**Model servers** or **Sessions**; attach their log from the original project and
sandbox policy.
If its log connection is lost, **Reconnect log** reattaches to the existing server.
**Stop server** ends only the model step, leaving its allocation available.
Cancelling or expiring the allocation ends its inference work as well.
