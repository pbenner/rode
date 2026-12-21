# Model servers

Manage inference independently of resource reservations. Use the project host
for direct CPU/GPU inference, or select a Slurm allocation. CPU-only hosts do not
need Slurm. Agent tools continue to run on the project host.

## Setup

A model server runs independently of terminal and notebook views. Install the
engine on the execution host, including any compute node used through Slurm:

- **vLLM:** use a recent release with the native
  [Messages API](https://docs.vllm.ai/en/latest/serving/integrations/claude_code/).
  Select its `vllm` executable, a local model folder or Hugging Face model ID,
  and the [tool-call parser](https://docs.vllm.ai/en/latest/features/tool_calling/)
  required by the model. For example, Qwen2.5-Coder uses `hermes`.
  Starting with a Hub ID lets vLLM download that model; its cache and network
  access must be available under the project's sandbox policy.
- **Ollama:** install a recent [Ollama release](https://docs.ollama.com/cli) with
  [Messages support](https://docs.ollama.com/api/anthropic-compatibility), and pull
  a model with tool-calling support before starting it in RODE. Enter its installed
  tag, such as `qwen3-coder:latest`. **Model store** selects the directory containing
  Ollama's `blobs` and `manifests`; its folder browser works on the project host.
  Leave it empty to use inherited `OLLAMA_MODELS` or Ollama's user default.
  The store must be accessible to your account on the execution host. A system
  Ollama service may use a different store from your account.
- **Colibri:** install [Colibri](https://github.com/JustVugg/colibri), prepare the
  model with its import tools, then select the `coli` executable and prepared
  model folder.

RODE does not install engines automatically. A launcher can be a full path
into a virtual environment or a site wrapper; it is an executable, not a shell
command line. Engines, model files and driver libraries must be accessible on
the execution host.

Opening RODE or Model servers does not start an engine or download a model. If a
launch fails, the server card shows **Failed** with setup guidance and diagnostics.
Use **Edit profile…** to correct its executable or model folder and start again;
**Dismiss** removes the failed record without cancelling the allocation. A missing
or stopped managed server is never replaced automatically with a cloud provider.

1. Open **Project tools → Model servers** (or **Models: Manage model servers**
   in the command palette) and click **Start model server…**. A running allocation
   card in Slurm also opens this tool with that job selected.
2. Select **Colibri**, **vLLM** or **Ollama**, then enter a profile name, executable path,
   model location and API model ID (a simple name such as `my-model`, without `/`,
   for vLLM and Ollama). For Ollama this is an API alias; its installed tag remains
   unchanged. **Browse…** beside each path opens the native file or folder picker
   on the project host, including over SSH. For vLLM, choose the
   model's tool-call parser. Set context and output tokens to limits supported
   by the model. Under **Run on**, choose
   **Project host** for direct execution or an existing Slurm allocation. Choose
   **CPU** or **GPU** under **Processor**; GPU is the default.
   vLLM CPU mode requires a CPU build; a GPU build is not converted into one.
   Under **vLLM settings**, adjust tensor parallel ranks, device memory budget,
   precision and an optional reasoning parser. Parallel ranks run on one node;
   reserve at least that many GPUs for GPU execution through Slurm.
   **Saved profile** loads a previous configuration and appears only after a
   profile has been saved. **Engine** selects the server software; unsaved edits
   appear as **Custom settings** in the profile selector.
   Choose **Save for → This project** for a project preset, or **This host** to
   reuse the profile across projects on that computer or SSH account. Host presets
   are saved in RODE's preferences on your desktop and labeled in the selector.
   Saving or starting a profile updates the selected scope only. A host preset
   grants no filesystem access: launching still uses the current project's sandbox.
   If its executable, model or cache is inaccessible, the server reports a failure;
   adjust the project's access rules or choose another path.
   To remove a preset, select it and click **Delete profile**. The current form
   values and running servers are kept; **Save profile** stores those values again.
   A stopped server's **Edit profile…** restores its original launch settings,
   even after deleting the preset. Open its server log first if it was discovered
   from another window and its preset is missing or matches different project/host settings.
3. To reserve resources first, choose **Create new allocation…** in **Run on**.
   The existing allocation form preserves the model draft. After submitting, the
   model form waits for that exact allocation to reach RUNNING and selects it.
   Closing the allocation form leaves the draft unchanged.
4. Check the destination on **Start on…**, then click it. Profiles are saved per
   host/project. RODE checks that the engine and selected model are ready;
   startup errors and recent diagnostics appear in the server card's log.
5. In Chat, select **Claude Code · model server** or **Codex · model server**.
   Choose the ready server in the visible **Model server** selector and start a
   new conversation. **Manage model servers…** opens the server manager directly;
   opening Agent settings is unnecessary.

The agent supplies coding tools; the selected model server supplies inference.
Managed Codex uses a native, stateless Responses adapter over the engine's Chat
Completions API, including streamed text/reasoning, function and custom tool calls,
inline user images and text tool results. The engine/model must support those features.
RODE enforces the selected model and output limit. Unsupported hosted tools,
server-side conversation references and non-streaming Responses requests fail
explicitly. No Colibri web UI or browser bridge is required.

Credentials and resolved loopback ports stay on the project host. Selecting a
server never starts it, signs in to a cloud service or downloads a model. An
unavailable selected server fails visibly; there is no cloud fallback.

For Colibri, **Thinking** is saved with the profile:

- **Server default** leaves the chat client's requests and Colibri defaults unchanged.
- **On** asks a compatible model to reason before answering.
- **Off** requests a direct answer. Thinking-only models can retain reasoning;
  non-thinking models cannot gain reasoning through this switch.

Explicit On/Off choices apply to Messages requests and managed Codex's Chat
Completions requests on both the project host and Slurm. Stop and start the server
to change its choice; saving a profile alone does not change a running server.
**Output tokens** covers thinking and the final
answer together. Give longer reasoning enough output room within the context.
Claude Code may still advertise effort levels such as **xhigh**, but Colibri's
[Messages API](https://github.com/JustVugg/colibri/blob/main/docs/api.md) does not
apply them. They do not enable thinking or set its depth. With Qwen3, Claude's
adaptive thinking request can leave reasoning off under **Server default**;
choose **On** to request reasoning explicitly. Fast replies alone do not indicate
whether reasoning was enabled.

Managed-model chats size individual file reads and MCP results to one eighth of
the configured context, up to Claude Code's usual 25,000-token limit. Shell output
uses the corresponding character budget, up to its usual 30,000 characters.
Stricter environment limits are kept. At 32,768 context tokens, these defaults are
4,096 tokens per read/MCP result and 16,384 characters per shell result. Larger
sources remain available through paged reads and searches; automatic compaction
stays enabled. Restart the agent chat after changing the server's context size.

Claude's **Auto** permission mode is disabled for managed model servers because
they do not provide its action classifier. These chats default to **Manual**
approval, including when Auto was previously saved; other explicitly selected
permission modes remain available. Your normal Claude connection keeps its saved
settings. Start a new chat to apply this behavior to a session that was already
running before an update.

An existing Slurm allocation is used only when selected under **Run on** or when
starting from that allocation's **Start model server…** button. The launch button
names its destination, and the server card shows **Project host** or **Slurm
allocation JOBID**. Reserving a GPU alone does not move a project-host server
into the allocation; stop that server and start one with the intended target.
If GPU-selected Colibri reports that no CUDA device is usable and falls back to
CPU, RODE marks the server **Failed**, retains its diagnostics and stops its model
worker. The allocation remains available. Check the target, GPU drivers, device
permissions and sandbox grants before restarting.

Ollama runs as a separate loopback instance, leaving an existing Ollama service
alone. RODE disables cloud inference and model pruning in its instance, checks
model availability and tool support, then preloads the selected model. It does
not pull, create or delete model tags. CPU selection forces CPU execution; GPU
selection requires the loaded model to use GPU memory. If the model pins
`num_ctx` in its Modelfile, match that value in the profile or choose another tag.

The Ollama gateway authenticates RODE clients, maps the API alias to the installed
tag and caps `max_tokens` at the profile's output limit while streaming replies.
Only Messages and model-discovery routes are exposed through this gateway.
Ollama's underlying loopback API has no native authentication, so local access on
the execution machine follows Ollama's own trust model.

For a Slurm target, the native worker runs through `srun --jobid=… --overlap`
and reapplies the captured project sandbox policy on compute. It preserves Slurm's
GPU visibility; it does not assign a physical GPU number. For sandboxed inference,
grant the model/cache, engine installation, driver libraries and required device
paths. Launch failure never retries on the login host or outside the sandbox.

For Slurm execution, inference stays on compute; the agent and its tools stay on
the project host. A framed relay over the scheduler step connects private loopback
endpoints, so compute-node SSH, externally bound HTTP ports and manual tunnels
are unnecessary. A generated capability protects each server and is passed
privately to its agent consumers, never stored in saved profiles.

**Keep server after disconnect** is off by default. A server also remains alive
while a native agent is using it. A running server retains its Slurm allocation,
even with the allocation's **Keep after disconnect** off. Persistent servers can be found again in
**Model servers** or **Terminals**; attach their log from the original project and
sandbox policy. If its log connection is lost, **Reconnect log** reattaches to the existing server.
**Stop server** ends only the model step. Its allocation remains while an allocation
view, another consumer or **Keep after disconnect** retains it.
Cancelling or expiring the allocation ends its inference work as well.
