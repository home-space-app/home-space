use leptos::{prelude::*, task::spawn_local};

use api_client::ApiError;
use client_core::{format::human_size, labels::edited_on};
use protocol::{Device, Event, FileVersion, Node, NodeId, NodeKind, TicketRequest};

use crate::{components::ErrorAlert, events, icon::Icon, load, locale::short_date, session};

const FOLDER_LABEL: &str = "Folder";

#[derive(Clone)]
struct Loaded {
    node: Node,
    versions: Vec<FileVersion>,
    devices: Vec<Device>,
    source_device: Option<String>,
}

async fn fetch(id: NodeId) -> Result<Loaded, ApiError> {
    let client = session::client();
    let node = client.get(id).await?;
    let versions = match node.kind {
        NodeKind::File => client.versions(id).await?,
        NodeKind::Folder => Vec::new(),
    };
    let devices = client.devices().await?;
    let properties = client.node_properties(id).await.unwrap_or_default();
    Ok(Loaded {
        node,
        versions,
        devices,
        source_device: properties.source_device,
    })
}

#[component]
pub fn DetailsPanel(
    id: NodeId,
    details: RwSignal<Option<NodeId>>,
    auth: session::Auth,
) -> impl IntoView {
    let state = RwSignal::new(None::<Loaded>);
    let error = RwSignal::new(None::<String>);
    let confirming = RwSignal::new(None::<i32>);

    let loaded = load::load(
        move || fetch(id),
        move |result| match result {
            Ok(loaded) => {
                state.set(Some(loaded));
                error.set(None);
            }
            Err(err) => error.set(Some(auth.fail(&err))),
        },
    );
    events::use_events(move |event| match event {
        Event::NodeDeleted { id: gone, .. } if gone == id => details.set(None),
        Event::NodeUpdated { node } if node.id == id => loaded.refetch(),
        Event::Resync => loaded.refetch(),
        _ => {}
    });

    let download = move |version: i32| {
        spawn_local(async move {
            let client = session::client();
            let request = TicketRequest::DownloadVersion {
                node_id: id,
                version,
            };
            match client.ticket(&request).await {
                Ok(ticket) => {
                    if let Some(window) = web_sys::window() {
                        let _ = window.location().set_href(&client.version_download_url(
                            id,
                            version,
                            &ticket.ticket,
                        ));
                    }
                }
                Err(err) => error.set(Some(auth.fail(&err))),
            }
        });
    };
    let delete = move |version: i32| {
        confirming.set(None);
        spawn_local(async move {
            if let Err(err) = session::client().delete_version(id, version).await {
                error.set(Some(auth.fail(&err)));
            }
            loaded.refetch();
        });
    };

    view! {
        <aside class="details" aria-label="Details">
            <header class="details__header">
                <h2 class="details__title">
                    {move || state.read().as_ref().map(|loaded| loaded.node.name.clone())}
                </h2>
                <button
                    class="button button--ghost button--small details__close-button"
                    aria-label="Close details"
                    on:click=move |_| details.set(None)
                >
                    <Icon name="close" />
                </button>
            </header>
            <ErrorAlert message=error />
            {move || {
                state
                    .get()
                    .map(|Loaded { node, versions, devices, source_device }| {
                        let is_file = node.kind == NodeKind::File;
                        let device = edited_on(node.edited_on, &devices);
                        let device_label = if is_file { "Edited on" } else { "Created on" };
                        let kind = if is_file { node.mime.clone() } else { FOLDER_LABEL.to_owned() };
                        view! {
                            <dl class="details__list">
                                <dt>"Type"</dt>
                                <dd>{kind}</dd>
                                {is_file
                                    .then(|| {
                                        view! {
                                            <dt>"Size"</dt>
                                            <dd>{human_size(node.size)}</dd>
                                            <dt>"Version"</dt>
                                            <dd>{node.version}</dd>
                                        }
                                    })}
                                <dt>"Created"</dt>
                                <dd>{short_date(node.created_at)}</dd>
                                <dt>"Modified"</dt>
                                <dd>{short_date(node.updated_at)}</dd>
                                {device
                                    .map(|device| {
                                        view! {
                                            <dt>{device_label}</dt>
                                            <dd>{device}</dd>
                                        }
                                    })}
                                {source_device
                                    .map(|device| {
                                        view! {
                                            <dt>"Uploaded from"</dt>
                                            <dd>{device}</dd>
                                        }
                                    })}
                            </dl>
                            {is_file
                                .then(|| {
                                    view! {
                                        <section class="details__versions">
                                            <h3 class="details__subtitle">"Previous versions"</h3>
                                            {if versions.is_empty() {
                                                view! {
                                                    <p class="details__empty">"No previous versions."</p>
                                                }
                                                    .into_any()
                                            } else {
                                                view! {
                                                    <ul class="details__version-list">
                                                        {versions
                                                            .into_iter()
                                                            .map(|version| {
                                                                let device = edited_on(version.edited_on, &devices);
                                                                view! {
                                                                    <VersionRow
                                                                        version
                                                                        device
                                                                        confirming
                                                                        on_download=Callback::new(download)
                                                                        on_delete=Callback::new(delete)
                                                                    />
                                                                }
                                                            })
                                                            .collect_view()}
                                                    </ul>
                                                }
                                                    .into_any()
                                            }}
                                        </section>
                                    }
                                })}
                        }
                    })
            }}
        </aside>
    }
}

#[component]
fn VersionRow(
    version: FileVersion,
    device: Option<String>,
    confirming: RwSignal<Option<i32>>,
    on_download: Callback<i32>,
    on_delete: Callback<i32>,
) -> impl IntoView {
    let number = version.version;
    let asking = move || confirming.get() == Some(number);
    view! {
        <li class="details__version">
            <div class="details__version-info">
                <span class="details__version-number">{format!("Version {number}")}</span>
                <span class="details__version-meta">
                    {
                        let meta = format!(
                            "{} · {}",
                            human_size(version.size),
                            short_date(version.modified_at),
                        );
                        match device {
                            Some(device) => format!("{meta} · {device}"),
                            None => meta,
                        }
                    }
                </span>
            </div>
            <div class="details__version-actions">
                {move || {
                    if asking() {
                        view! {
                            <button
                                class="button button--danger button--small"
                                on:click=move |_| on_delete.run(number)
                            >
                                "Delete"
                            </button>
                            <button
                                class="button button--ghost button--small"
                                on:click=move |_| confirming.set(None)
                            >
                                "Cancel"
                            </button>
                        }
                            .into_any()
                    } else {
                        view! {
                            <button
                                class="button button--ghost button--small"
                                aria-label=format!("Download version {number}")
                                on:click=move |_| on_download.run(number)
                            >
                                <Icon name="download" />
                            </button>
                            <button
                                class="button button--ghost button--small"
                                aria-label=format!("Delete version {number}")
                                on:click=move |_| confirming.set(Some(number))
                            >
                                <Icon name="delete" />
                            </button>
                        }
                            .into_any()
                    }
                }}
            </div>
        </li>
    }
}
