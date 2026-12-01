use anyhow::{Context, Result, bail};
use time::OffsetDateTime;

use cluster::{PrimaryClient, VERSION, new_token, token_hash};
use db::{
    Db,
    replication::{ClusterState, Role},
};

use crate::cli::ClusterCommand;

pub async fn run(command: ClusterCommand, db: &Db) -> Result<()> {
    match command {
        ClusterCommand::Init { name } => init(db, &name).await,
        ClusterCommand::AddSecondary { name } => add_secondary(db, &name).await,
        ClusterCommand::RemoveSecondary { name } => remove_secondary(db, &name).await,
        ClusterCommand::Join { url, token, name } => join(db, &url, &token, &name).await,
        ClusterCommand::Status => status(db).await,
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

async fn init(db: &Db, name: &str) -> Result<()> {
    if let Some(state) = state(db).await? {
        bail!(
            "this instance is already the {} \"{}\"",
            state.role.as_str(),
            state.name
        );
    }
    db.init_primary(name)
        .await
        .context("making this instance the primary")?;
    println!("This instance, \"{name}\", is now the primary. Every change is recorded for its");
    println!("secondaries from now on. Add one with:");
    println!();
    println!("  homespace-ctl cluster add-secondary --name <name>");
    Ok(())
}

async fn add_secondary(db: &Db, name: &str) -> Result<()> {
    require_role(db, Role::Primary).await?;
    let token = new_token();
    db.add_peer(name, &token_hash(&token))
        .await
        .with_context(|| format!("registering \"{name}\" (is the name taken?)"))?;
    println!("Registered the secondary \"{name}\". On it, a fresh install with an empty database");
    println!("and the same HOMESPACE_SECRETS_KEY, JWT secret and public URL, run:");
    println!();
    println!("  homespace-ctl cluster join <this server's URL> --name {name} --token {token}");
    println!();
    println!("The token is shown only now.");
    Ok(())
}

async fn remove_secondary(db: &Db, name: &str) -> Result<()> {
    require_role(db, Role::Primary).await?;
    if !db
        .remove_peer(name)
        .await
        .context("removing the secondary")?
    {
        bail!("there is no secondary \"{name}\"");
    }
    println!("Removed the secondary \"{name}\"; its token no longer works.");
    Ok(())
}

async fn join(db: &Db, url: &str, token: &str, name: &str) -> Result<()> {
    if let Some(state) = state(db).await? {
        bail!(
            "this instance is already the {} \"{}\"",
            state.role.as_str(),
            state.name
        );
    }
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
    let client = PrimaryClient::new(url, token)?;
    let hello = client
        .hello()
        .await
        .with_context(|| format!("asking the primary at {url}"))?;
    if hello.version != VERSION {
        bail!(
            "the primary runs version {}, this one {VERSION}; run the same version on both",
            hello.version
        );
    }
    db.join_as_secondary(name, url, token)
        .await
        .context("making this instance a secondary")?;
    println!(
        "This instance, \"{name}\", is now a secondary of \"{}\". The running server loads a",
        hello.name
    );
    println!("snapshot, then copies every change; `homespace-ctl cluster status` shows how far.");
    Ok(())
}

async fn status(db: &Db) -> Result<()> {
    let Some(state) = state(db).await? else {
        println!("Standalone: this instance is not part of a cluster.");
        return Ok(());
    };
    println!(
        "{} \"{}\" (epoch {})",
        title(state.role),
        state.name,
        state.epoch
    );
    match state.role {
        Role::Primary => primary_status(db).await,
        Role::Secondary => secondary_status(&state).await,
    }
}

fn title(role: Role) -> &'static str {
    match role {
        Role::Primary => "Primary",
        Role::Secondary => "Secondary",
    }
}

async fn primary_status(db: &Db) -> Result<()> {
    let head = db.log_position().await?.map_or(0, |head| head.seq);
    println!("Log: seq {head}");
    let peers = db.peers().await?;
    if peers.is_empty() {
        println!("No secondaries yet.");
    }
    for peer in peers {
        let progress = match peer.applied_seq {
            Some(applied) => format!("{} behind", head.saturating_sub(applied)),
            None => "no snapshot yet".to_owned(),
        };
        println!(
            "  {}: {progress}, {} blobs pending, last seen {}",
            peer.name,
            peer.pending_blobs.unwrap_or(0),
            ago(peer.last_seen_at)
        );
    }
    Ok(())
}

async fn secondary_status(state: &ClusterState) -> Result<()> {
    let url = state.primary_url.as_deref().unwrap_or_default();
    println!("Primary: {url}, last contact {}", ago(state.last_contact));
    if let Some(error) = &state.last_error {
        println!("Last error: {error}");
    }
    let head = match PrimaryClient::new(url, state.token.as_deref().unwrap_or_default()) {
        Ok(client) => client.hello().await.ok().map(|hello| hello.head),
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
