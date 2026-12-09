//! Text notebook codecs run on the captured project host. The GUI retains nbformat
//! internally; only encoded source reaches the ordinary revision-checked writer.
use super::*;
use crate::{extensions::Invocation, project};
use anyhow::{Context, Result, ensure};

pub(super) enum Format {
    Plain,
    Codec(Result<Box<Invocation>, String>),
}

/// Pin a save to the original codec. Disabling/removing it must fail the save,
/// rather than silently writing nbformat JSON over the user's text document.
pub(super) fn capture(app: &EditorApp, request: &Request, job: &Job) -> Format {
    let (path, operation, identity, retained) = match (request, job) {
        (Request::Read { path } | Request::ReadAuto { path }, _)
            if app.feature(crate::extensions::Feature::Notebooks) =>
        {
            let identity = if let Job::Reload { id, .. } = job {
                app.documents
                    .by_id(*id)
                    .and_then(|doc| doc.notebook_codec())
            } else {
                None
            };
            (path, "notebook.decode", identity, identity.is_some())
        }
        (Request::Write { path, .. }, Job::Save { id, .. }) => {
            let Some(doc) = app.documents.by_id(*id) else {
                return Format::Plain;
            };
            if doc.feature() != Some(crate::extensions::Feature::Notebooks) {
                return Format::Plain;
            }
            let retained =
                doc.path.as_deref() == Some(path.as_str()) && doc.notebook_codec().is_some();
            if crate::notebook::is_path(path) && !retained {
                return Format::Plain;
            }
            (path, "notebook.encode", doc.notebook_codec(), retained)
        }
        _ => return Format::Plain,
    };
    let registry = &app.extensions.registry;
    let provider = if retained {
        identity.and_then(|id| registry.notebook_codec(id))
    } else {
        registry.notebook_provider(path, identity)
    };
    let Some(provider) = provider else {
        return if operation == "notebook.encode" || retained {
            Format::Codec(Err("The notebook's format extension is unavailable or the destination format does not match. Enable it, or Save As .ipynb.".into()))
        } else {
            Format::Plain
        };
    };
    let invocation = registry.invocation(
        provider,
        operation.into(),
        Some(path.clone()),
        String::new(),
    );
    Format::Codec(invocation.map(Box::new).map_err(|e| format!("{e:#}")))
}

fn convert(
    target: &execution::Target,
    invocation: &Invocation,
    text: String,
    cancel: &AtomicBool,
) -> Result<String> {
    ensure!(
        !cancel.load(Ordering::Acquire),
        "Notebook format settings changed; retry the operation."
    );
    let mut captured = invocation.clone();
    captured.text = text;
    let request = project::Request::Extension {
        root: target
            .plan()
            .context("Notebook conversion requires a project")?
            .root
            .clone(),
        invocation: captured,
    };
    let project::Response::Extension(reply) = target.extension_request(&request, cancel)? else {
        anyhow::bail!("Missing notebook conversion reply")
    };
    reply.validate(&invocation.operation)?;
    reply.text.context("The notebook codec returned no text")
}

pub(super) fn execute(
    target: &execution::Target,
    request: &Request,
    format: &Format,
    cancel: &AtomicBool,
) -> Result<Response> {
    let Format::Codec(invocation) = format else {
        return target.request(request);
    };
    let invocation = invocation
        .as_ref()
        .map_err(|error| anyhow::anyhow!(error.clone()))?;
    if let Request::Write {
        path,
        text,
        expected,
    } = request
    {
        let mut book: serde_json::Value =
            serde_json::from_str(text).context("Invalid internal notebook snapshot")?;
        // Text notebook formats do not persist display outputs. Avoid sending large
        // image/HTML bundles through a codec which only needs sources and metadata.
        for cell in book["cells"]
            .as_array_mut()
            .context("Missing notebook cells")?
        {
            if cell["cell_type"] == "code" {
                cell["outputs"] = serde_json::json!([]);
                cell["execution_count"] = serde_json::Value::Null;
            }
        }
        let text = convert(target, invocation, serde_json::to_string(&book)?, cancel)?;
        ensure!(
            !cancel.load(Ordering::Acquire),
            "Notebook format settings changed; save again."
        );
        let mut response = target.request(&Request::Write {
            path: path.clone(),
            text,
            expected: expected.clone(),
        })?;
        response.notebook_codec = Some(invocation.extension.clone());
        return Ok(response);
    }
    target.request(request)
}

pub(super) fn decode(
    target: &execution::Target,
    response: &mut Response,
    format: &Format,
    cancel: &AtomicBool,
) {
    let Format::Codec(Ok(invocation)) = format else {
        return;
    };
    let result = convert(target, invocation, response.text.clone(), cancel).and_then(|text| {
        let book = crate::notebook::Notebook::parse(&text)?;
        let text = book.serialize()?;
        Ok((text, book))
    });
    match result {
        Ok((text, book)) => {
            response.notebook = Some(Ok(book));
            response.text = text;
            response.notebook_codec = Some(invocation.extension.clone());
        }
        Err(error) => {
            response.notebook = Some(Err(format!(
                "Notebook format: {error:#}. Original source is preserved."
            )));
        }
    }
}
