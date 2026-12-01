use std::{path::Path, time::Duration};

use anyhow::{Context, Result, bail};
use time::OffsetDateTime;

use cluster::{PeerClient, VERSION, new_token, rejoin, switchover, token_hash};
use db::{
    Db,
    replication::{ClusterState, NewPrimary, NewSecondary, Role},
};
use files::BlobStore;

use crate::cli::ClusterCommand;

pub async fn run(command: ClusterCommand, db: &Db) -> Result<()> {
    match command {
        ClusterCommand::Init { name, url } => init(db, &name, &url).await,
        ClusterCommand::AddSecondary { name } => add_secondary(db, &name).await,
        ClusterCommand::RemoveSecondary { name } => remove_secondary(db, &name).await,
        ClusterCommand::Join {
            primary_url,
            token,
            name,
            url,
        } => join(db, &primary_url, &token, &name, &url).await,
        ClusterCommand::Status => status(db).await,
        ClusterCommand::Promote { yes, force } => promote(db, yes, force).await,
        ClusterCommand::Switchover { timeout_secs } => {
            run_switchover(db, Duration::from_secs(timeout_secs)).await
        }
        ClusterCommand::Rejoin {
            primary,
            token,
            storage_root,
            yes,
        } => run_rejoin(db, primary.as_deref(), token.as_deref(), &storage_root, yes).await,
        ClusterCommand::Leave { yes } => leave(db, yes).await,
    }
}

async fn state(db: &Db) -> Result<Option<ClusterState>> {
    db.cluster_state()
        .await
        .context("reading the cluster state (is the server upgraded and started once?)")
}

async fn require_role(db: &Db, role: Role) -> Result<ClusterState> {
    match state(db).await? {
        Some(state) if state.role == role => Ok(state),
        Some(state) => bail!(
            "this instance is the {} of a cluster, not a {}",
            state.role.as_str(),
            role.as_str()
        ),
        None => bail!(
            "this instance is standalone; run `homespace-ctl cluster init` on the primary first"
        ),
    }
}

async fn require_standalone(db: &Db) -> Result<()> {
    if let Some(state) = state(db).await? {
        bail!(
            "this instance is already the {} \"{}\"",
            state.role.as_str(),
            state.name
        );
    }
    Ok(())
}

async fn init(db: &Db, name: &str, url: &str) -> Result<()> {
    require_standalone(db).await?;
    let token = new_token();
    db.init_primary(NewPrimary {
        name,
        url,
        token: &token,
        token_hash: &token_hash(&token),
    })
    .await
    .context("making this instance the primary")?;
    println!("This instance, \"{name}\", is now the primary. Every change is recorded for its");
    println!("secondaries from now on. Add one with:");
    println!();
    println!("  homespace-ctl cluster add-secondary --name <name>");
    Ok(())
}

async fn add_secondary(db: &Db, name: &str) -> Result<()> {
    let state = require_role(db, Role::Primary).await?;
    let token = new_token();
    db.add_member(name, &token_hash(&token))
        .await
        .with_context(|| format!("registering \"{name}\" (is the name taken?)"))?;
    let url = state.url.as_deref().unwrap_or("<this server's URL>");
    println!("Registered the secondary \"{name}\". On it, a fresh install with an empty database");
    println!("and the same HOMESPACE_SECRETS_KEY, JWT secret, single sign-on settings and public");
    println!("URL (for every tenant), run:");
    println!();
    println!("  homespace-ctl cluster join {url} --name {name} --url <its URL> --token {token}");
    println!();
    println!("The token is shown only now.");
    Ok(())
}

async fn remove_secondary(db: &Db, name: &str) -> Result<()> {
    let state = require_role(db, Role::Primary).await?;
    if name == state.name {
        bail!("\"{name}\" is this instance");
    }
    if !db
        .remove_member(name)
        .await
        .context("removing the secondary")?
    {
        bail!("there is no secondary \"{name}\"");
    }
    println!("Removed the secondary \"{name}\"; its token no longer works.");
    Ok(())
}

async fn join(db: &Db, primary_url: &str, token: &str, name: &str, url: &str) -> Result<()> {
    require_standalone(db).await?;
    if db
        .has_users()
        .await
        .context("checking the database is empty")?
    {
        bail!(
            "this database already has accounts; a secondary starts empty and copies everything \
             from its primary"
        );
    }
    let client = PeerClient::new(primary_url, token)?;
    let hello = client
        .hello(Some(url))
        .await
        .with_context(|| format!("asking the primary at {primary_url}"))?;
    if hello.version != VERSION {
        bail!(
            "the primary runs version {}, this one {VERSION}; run the same version on both",
            hello.version
        );
    }
    if hello.peer != name {
        bail!(
            "the primary registered this token as \"{}\", not \"{name}\"",
            hello.peer
        );
    }
    db.join_as_secondary(NewSecondary {
        name,
        url,
        primary_url,
        token,
        member_id: hello.member_id,
    })
    .await
    .context("making this instance a secondary")?;
    println!(
        "This instance, \"{name}\", is now a secondary of \"{}\". The running server loads a",
        hello.name
    );
    println!("snapshot, then copies every change; `homespace-ctl cluster status` shows how far.");
    println!("It loads nothing while its secrets key, JWT secret, single sign-on settings or");
    println!("public URL differ from the primary's: `status` then names the setting.");
    Ok(())
}

async fn status(db: &Db) -> Result<()> {
    let Some(state) = state(db).await? else {
        println!("Standalone: this instance is not part of a cluster.");
        return Ok(());
    };
    let fenced = if state.fenced {
        ", fenced: it takes no writes"
    } else {
        ""
    };
    println!(
        "{} \"{}\" (epoch {}{fenced})",
        title(state.role),
        state.name,
        state.epoch
    );
    if let Some(url) = &state.url {
        println!("Reached at {url}");
    }
    match state.role {
        Role::Primary => primary_status(db, &state).await?,
        Role::Secondary => secondary_status(&state).await,
    }
    others_status(db, &state).await
}

fn title(role: Role) -> &'static str {
    match role {
        Role::Primary => "Primary",
        Role::Secondary => "Secondary",
    }
}

async fn primary_status(db: &Db, state: &ClusterState) -> Result<()> {
    let head = db.log_position().await?.map_or(0, |head| head.seq);
    println!("Log: seq {head}");
    let members = db.members().await?;
    let secondaries = members
        .iter()
        .filter(|member| Some(member.id) != state.member_id && member.name != state.name)
        .collect::<Vec<_>>();
    if secondaries.is_empty() {
        println!("No secondaries yet.");
    }
    for member in secondaries {
        let progress = match member.applied_seq {
            Some(applied) => format!("{} behind", head.saturating_sub(applied)),
            None => "no snapshot yet".to_owned(),
        };
        println!(
            "  {}: {progress}, {} blobs pending, last seen {}",
            member.name,
            member.pending_blobs.unwrap_or(0),
            ago(member.last_seen_at)
        );
    }
    Ok(())
}

async fn secondary_status(state: &ClusterState) {
    let url = state.primary_url.as_deref().unwrap_or_default();
    println!("Primary: {url}, last contact {}", ago(state.last_contact));
    if let Some(error) = &state.last_error {
        println!("Last error: {error}");
    }
    let head = match PeerClient::new(url, state.token.as_deref().unwrap_or_default()) {
        Ok(client) => client.status().await.ok().and_then(|status| status.head),
        Err(_) => None,
    };
    match (state.applied_seq, head) {
        (None, _) => println!("Loading the first snapshot."),
        (Some(applied), Some(head)) => println!(
            "Applied seq {applied}, {} behind",
            head.saturating_sub(applied)
        ),
        (Some(applied), None) => println!("Applied seq {applied}; the primary is unreachable"),
    }
    println!("{} blobs still to copy", state.pending_blobs);
}

/// What each other instance says about itself.
async fn others_status(db: &Db, state: &ClusterState) -> Result<()> {
    let Some(token) = &state.token else {
        return Ok(());
    };
    let others = db
        .members()
        .await?
        .into_iter()
        .filter(|member| Some(member.id) != state.member_id)
        .filter_map(|member| member.url.map(|url| (member.name, url)))
        .collect::<Vec<_>>();
    if others.is_empty() {
        return Ok(());
    }
    println!("Instances:");
    for (name, url) in others {
        let answer = match PeerClient::new(&url, token)?.status().await {
            Ok(status) => format!(
                "{}{}, epoch {}, seq {}",
                status.role,
                if status.fenced { " (fenced)" } else { "" },
                status.epoch,
                status
                    .head
                    .map_or_else(|| "none yet".to_owned(), |head| head.to_string())
            ),
            Err(err) => format!("unreachable ({err})"),
        };
        println!("  {name} at {url}: {answer}");
    }
    Ok(())
}

fn ago(at: Option<OffsetDateTime>) -> String {
    match at {
        Some(at) => {
            let seconds = (OffsetDateTime::now_utc() - at).whole_seconds().max(0);
            format!("{seconds} s ago")
        }
        None => "never".to_owned(),
    }
}

async fn promote(db: &Db, yes: bool, force: bool) -> Result<()> {
    let state = require_role(db, Role::Secondary).await?;
    let Some(applied) = state.applied_seq else {
        bail!("this secondary has not loaded its first snapshot: it has nothing to serve");
    };
    if !force
        && let (Some(url), Some(token)) = (&state.primary_url, &state.token)
        && let Ok(status) = PeerClient::new(url, token)?.status().await
        && status.is_primary()
        && !status.fenced
    {
        bail!(
            "the primary \"{}\" still answers: use `homespace-ctl cluster switchover`, which \
             loses no writes, or pass --force",
            status.name
        );
    }
    if !yes {
        bail!(
            "this makes \"{}\" the primary from seq {applied} on. Whatever the old primary wrote \
             after that is not here; when it comes back it stops taking writes, and \
             `homespace-ctl cluster rejoin` on it saves its newer files to Lost & Found. Pass \
             --yes to go ahead",
            state.name
        );
    }
    let promoted = db.promote().await.context("promoting this instance")?;
    println!(
        "\"{}\" is now the primary (epoch {}). Point the proxy at it.",
        promoted.name, promoted.epoch
    );
    if state.pending_blobs > 0 {
        println!(
            "{} files and versions had no content copied yet; they cannot be downloaded until \
             the old primary rejoins.",
            state.pending_blobs
        );
    }
    println!("Other secondaries follow it within seconds once they reach it.");
    Ok(())
}

async fn run_switchover(db: &Db, timeout: Duration) -> Result<()> {
    let state = require_role(db, Role::Secondary).await?;
    println!("Asking the primary to stop taking writes, then catching up…");
    let promoted = switchover(db, timeout).await.context("switching over")?;
    println!(
        "\"{}\" is now the primary (epoch {}); the old primary follows it within seconds.",
        promoted.name, promoted.epoch
    );
    println!("Point the proxy at this instance.");
    if state.url.is_none() {
        println!("This instance has no URL recorded, so the others cannot find it by themselves.");
    }
    Ok(())
}

async fn run_rejoin(
    db: &Db,
    primary: Option<&str>,
    token: Option<&str>,
    storage_root: &Path,
    yes: bool,
) -> Result<()> {
    let Some(state) = state(db).await? else {
        bail!("this instance is standalone; use `homespace-ctl cluster join`");
    };
    if !yes {
        bail!(
            "this replaces everything on \"{}\" with a copy of the current primary. Files it \
             wrote that the primary lacks go to their owners' Lost & Found there first; its \
             other changes are dropped. Pass --yes to go ahead",
            state.name
        );
    }
    let store = BlobStore::open(storage_root)
        .await
        .with_context(|| format!("opening {}", storage_root.display()))?;
    let today = OffsetDateTime::now_utc().date();
    let date = format!(
        "{}-{:02}-{:02}",
        today.year(),
        u8::from(today.month()),
        today.day()
    );
    let folder = format!("Recovered from {} {date}", state.name);
    let rejoined = rejoin(db, &store, primary, token, &folder)
        .await
        .context("rejoining")?;
    let recovered = rejoined.recovered;
    if recovered.sent + recovered.refused > 0 {
        println!(
            "Sent {} files to their owners' Lost & Found on \"{}\", in \"{folder}\".",
            recovered.sent, rejoined.primary
        );
    }
    if recovered.refused > 0 {
        println!(
            "{} files were refused (an account the primary does not have, or no room left); \
             they are gone once the snapshot loads.",
            recovered.refused
        );
    }
    println!(
        "\"{}\" is a secondary of \"{}\" at {} now; the running server loads a snapshot.",
        state.name, rejoined.primary, rejoined.url
    );
    Ok(())
}

async fn leave(db: &Db, yes: bool) -> Result<()> {
    let state = state(db).await?;
    let Some(state) = state else {
        println!("This instance is already standalone.");
        return Ok(());
    };
    if !yes {
        bail!(
            "this makes the {} \"{}\" standalone: a primary stops recording changes for its \
             secondaries, a secondary stops following. Pass --yes to go ahead",
            state.role.as_str(),
            state.name
        );
    }
    db.leave_cluster().await.context("leaving the cluster")?;
    println!("This instance is standalone now.");
    Ok(())
}
