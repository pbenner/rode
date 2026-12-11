//! Dispatch requests only after authenticated admission and protocol negotiation.
use super::*;

pub(super) fn handle(server: &Arc<Server>, authenticated: auth::Authenticated) -> Result<()> {
    let (mut stream, request) = authenticated.into_parts();
    if let Request::AttachRuntime { id, policy } = &request {
        return server.runtimes.attach(stream, id, policy);
    }
    if let Request::AttachAgent { id, policy, owner } = &request {
        return server
            .agents
            .attach(stream, id, policy, owner.clone(), None);
    }
    if let Request::TakeOverAgent {
        id,
        policy,
        expected,
        owner,
    } = &request
    {
        return server
            .agents
            .attach(stream, id, policy, owner.clone(), Some(expected));
    }
    if let Request::Attach { id, policy } = &request {
        return server.attach_terminal(stream, id, policy);
    }
    let response = (|| -> Result<Response> {
        Ok(match request {
            Request::Protocol => Response::Protocol(PROTOCOL),
            Request::Tunnels => Response::Tunnels(server.tunnels.list()),
            Request::StartTunnel { id, spec } => {
                let _creation = server.sessions.lock().unwrap();
                ensure!(
                    !server.stop.load(Ordering::Acquire),
                    "Session service is stopping"
                );
                Response::Tunnel(Box::new(server.tunnels.start(id, spec)?))
            }
            Request::StopTunnel { id } => {
                server.tunnels.stop(&id);
                Response::Ok
            }
            Request::Runtimes => Response::Runtimes(server.runtimes.list()),
            Request::CreateRuntime { spec } => {
                let _sessions = server.sessions.lock().unwrap();
                ensure!(
                    !server.stop.load(Ordering::Acquire),
                    "Session service is stopping"
                );
                Response::Runtime(Box::new(server.runtimes.create(*spec)?))
            }
            Request::EndRuntime { id, policy } => {
                server.runtimes.end(&id, &policy)?;
                Response::Ok
            }
            Request::AttachRuntime { .. } => unreachable!(),
            Request::Agents => Response::Agents(server.agents.list()),
            Request::CreateAgent { spec } => {
                let _creation = server.sessions.lock().unwrap();
                ensure!(
                    !server.stop.load(Ordering::Acquire),
                    "Session service is stopping"
                );
                let mut spec = *spec;
                let dependency = if spec.config.provider == rode_agent_core::Provider::Claude
                    && !spec.config.model_server.is_empty()
                {
                    let (endpoint, lease) = server.runtimes.inference(
                        &spec.config.model_server,
                        &spec.policy,
                        &spec.plan.root,
                    )?;
                    endpoint.configure(&mut spec.config, &mut spec.env);
                    Some(lease)
                } else {
                    None
                };
                Response::Agent(server.agents.create(spec, dependency)?)
            }
            Request::EndAgent { id, policy } => {
                server.agents.end(&id, &policy)?;
                Response::Ok
            }
            Request::AttachAgent { .. } | Request::TakeOverAgent { .. } => unreachable!(),
            Request::List => {
                let sessions = server.sessions.lock().unwrap();
                let mut infos: Vec<_> = sessions.values().map(|session| session.info()).collect();
                infos.sort_by_key(|info| info.created);
                Response::Sessions(infos)
            }
            request @ Request::Create { .. } => Response::Session(server.create(request)?),
            Request::Rename { id, policy, name } => {
                Response::Session(server.rename(&id, &policy, name)?)
            }
            Request::SetPersistence {
                id,
                policy,
                persistent,
            } => Response::Session(server.set_persistence(&id, &policy, persistent)?),
            Request::End { id, policy } => {
                server.end_terminal(&id, &policy)?;
                Response::Ok
            }
            Request::Shutdown => {
                let sessions = server.sessions.lock().unwrap();
                ensure!(
                    !server.tunnels.live(),
                    "Stop SSH tunnels before stopping the service"
                );
                ensure!(
                    !server.runtimes.live(),
                    "End notebook/debugger runtimes before stopping the service"
                );
                ensure!(
                    !server.agents.live(),
                    "End running agents before stopping the service"
                );
                ensure!(
                    sessions.values().all(|session| !session.info().alive),
                    "End running terminals before stopping the service"
                );
                server.stop.store(true, Ordering::Release);
                Response::Ok
            }
            Request::Attach { .. } => unreachable!(),
        })
    })();
    let response = response.unwrap_or_else(|error| Response::Error(format!("{error:#}")));
    send_json(&mut stream, &response)
}
