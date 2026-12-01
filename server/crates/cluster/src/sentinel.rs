//! Every instance of a cluster asks the others for their epoch every few seconds. That is the
//! fencing of docs/todo/replication.md: a primary that sees a newer epoch stops taking writes,
//! and follows the new primary by itself when it wrote nothing the new one lacks. A secondary
//! whose primary was replaced moves to the new one.

use std::time::Duration;

use time::OffsetDateTime;

use db::{
    Db,
    replication::{ClusterState, Member, Role},
};

use crate::{ClusterError, client::PeerClient, wire::Status};

const EVERY: Duration = Duration::from_secs(5);
/// A secondary not heard from for this long no longer holds back its primary's handover.
const GONE: time::Duration = time::Duration::seconds(60);

/// This instance, as the sentinel weighs it against the others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Own {
    pub role: Role,
    pub fenced: bool,
    pub epoch: i64,
    /// A primary's last seq, or how far a secondary applied.
    pub head: Option<i64>,
    pub primary_url: Option<String>,
    /// On a primary: whether every secondary still in touch has what it wrote.
    pub secondaries_caught_up: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Stay,
    /// Stop taking writes: another instance is at a newer epoch.
    Fence {
        epoch: i64,
    },
    /// Become, or stay, a secondary of the primary at `url`: from `applied` if this instance's
    /// data is a prefix of the new primary's, otherwise from a snapshot.
    Follow {
        url: String,
        applied: Option<i64>,
        epoch: i64,
    },
}

/// What this instance should do, given what the others said.
pub fn judge(own: &Own, others: &[Status]) -> Verdict {
    let leader = others
        .iter()
        .filter(|other| other.is_primary() && !other.fenced && other.url.is_some())
        .max_by_key(|other| other.epoch);
    match own.role {
        Role::Primary => judge_primary(own, others, leader),
        Role::Secondary => judge_secondary(own, others, leader),
    }
}

fn judge_primary(own: &Own, others: &[Status], leader: Option<&Status>) -> Verdict {
    let Some(newest) = others
        .iter()
        .map(|other| other.epoch)
        .max()
        .filter(|newest| *newest > own.epoch)
    else {
        return Verdict::Stay;
    };
    if let Some(leader) = leader.filter(|leader| leader.epoch > own.epoch)
        && let (Some(head), Some(next)) = (own.head, leader.first_seq_after(own.epoch))
        && head < next
        && own.secondaries_caught_up
        && let Some(url) = &leader.url
    {
        return Verdict::Follow {
            url: url.clone(),
            applied: Some(head),
            epoch: leader.epoch,
        };
    }
    if own.fenced {
        Verdict::Stay
    } else {
        Verdict::Fence { epoch: newest }
    }
}

fn judge_secondary(own: &Own, others: &[Status], leader: Option<&Status>) -> Verdict {
    let Some(leader) = leader.filter(|leader| leader.epoch > own.epoch) else {
        return Verdict::Stay;
    };
    let Some(url) = &leader.url else {
        return Verdict::Stay;
    };
    if own.primary_url.as_ref() == Some(url) {
        return Verdict::Stay;
    }
    // Drain the old primary first, while it is there and has more: it hands over only once
    // its secondaries have everything it wrote.
    let draining = others.iter().any(|other| {
        other.is_primary()
            && other.url.is_some()
            && other.url == own.primary_url
            && match (own.head, other.head) {
                (Some(applied), Some(head)) => applied < head,
                _ => false,
            }
    });
    if draining {
        return Verdict::Stay;
    }
    let applied = match (own.head, leader.first_seq_after(own.epoch)) {
        (Some(applied), Some(next)) if applied < next => Some(applied),
        _ => None,
    };
    Verdict::Follow {
        url: url.clone(),
        applied,
        epoch: leader.epoch,
    }
}

pub struct Sentinel;

impl Sentinel {
    /// Checks the other instances every few seconds, until the process ends.
    pub fn spawn(db: Db) {
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(EVERY).await;
                if let Err(err) = Self::check(&db).await {
                    tracing::warn!(error = %err, "checking the other instances failed");
                }
            }
        });
    }

    /// Asks the others once and acts on what they said.
    pub async fn check(db: &Db) -> Result<Verdict, ClusterError> {
        let Some(state) = db.cluster_state().await? else {
            return Ok(Verdict::Stay);
        };
        let Some(token) = state.token.clone() else {
            return Ok(Verdict::Stay);
        };
        let members = db.members().await?;
        let others = ask_others(&state, &token, &members).await?;
        let own = own(db, &state, &members, &others).await?;
        let verdict = judge(&own, &others);
        match &verdict {
            Verdict::Stay => {}
            Verdict::Fence { epoch } => {
                db.fence().await?;
                tracing::error!(
                    epoch,
                    "another instance is primary at a newer epoch: this one stopped taking \
                     writes. If it wrote changes the new primary lacks, run \
                     `homespace-ctl cluster rejoin`"
                );
            }
            Verdict::Follow {
                url,
                applied,
                epoch,
            } => {
                db.become_secondary(url, &token, *applied, *epoch).await?;
                tracing::warn!(%url, epoch, ?applied, "following the new primary");
            }
        }
        Ok(verdict)
    }
}

async fn ask_others(
    state: &ClusterState,
    token: &str,
    members: &[Member],
) -> Result<Vec<Status>, ClusterError> {
    let mut others = Vec::new();
    for member in members {
        let Some(url) = member.url.as_deref() else {
            continue;
        };
        if Some(member.id) == state.member_id || Some(url) == state.url.as_deref() {
            continue;
        }
        match PeerClient::new(url, token)?
            .at_epoch(state.epoch)
            .status()
            .await
        {
            Ok(status) => others.push(status),
            Err(err) => tracing::debug!(member = %member.name, error = %err, "no status"),
        }
    }
    Ok(others)
}

async fn own(
    db: &Db,
    state: &ClusterState,
    members: &[Member],
    others: &[Status],
) -> Result<Own, ClusterError> {
    let head = match state.role {
        Role::Primary => db.log_position().await?.map(|position| position.seq),
        Role::Secondary => state.applied_seq,
    };
    let leaders = others
        .iter()
        .filter(|other| other.is_primary())
        .filter_map(|other| other.member_id)
        .collect::<Vec<_>>();
    let now = OffsetDateTime::now_utc();
    let secondaries_caught_up = members
        .iter()
        .filter(|member| Some(member.id) != state.member_id && !leaders.contains(&member.id))
        .filter(|member| member.last_seen_at.is_some_and(|seen| now - seen < GONE))
        .all(|member| match (member.applied_seq, head) {
            (Some(applied), Some(head)) => applied >= head,
            _ => false,
        });
    Ok(Own {
        role: state.role,
        fenced: state.fenced,
        epoch: state.epoch,
        head,
        primary_url: state.primary_url.clone(),
        secondaries_caught_up,
    })
}

#[cfg(test)]
mod tests {
    use crate::wire::EpochStart;

    use super::*;

    fn status(name: &str, role: &str, fenced: bool, epoch: i64, head: i64) -> Status {
        Status {
            member_id: None,
            name: name.to_owned(),
            role: role.to_owned(),
            fenced,
            epoch,
            head: Some(head),
            url: Some(format!("https://{name}.lan")),
            primary_url: None,
            epochs: vec![
                EpochStart {
                    epoch: 1,
                    first_seq: 1,
                },
                EpochStart {
                    epoch: 2,
                    first_seq: 101,
                },
            ],
        }
    }

    fn old_primary(head: i64, fenced: bool) -> Own {
        Own {
            role: Role::Primary,
            fenced,
            epoch: 1,
            head: Some(head),
            primary_url: None,
            secondaries_caught_up: true,
        }
    }

    fn secondary(primary: &str, applied: i64) -> Own {
        Own {
            role: Role::Secondary,
            fenced: false,
            epoch: 1,
            head: Some(applied),
            primary_url: Some(format!("https://{primary}.lan")),
            secondaries_caught_up: true,
        }
    }

    fn follow(url: &str, applied: Option<i64>) -> Verdict {
        Verdict::Follow {
            url: format!("https://{url}.lan"),
            applied,
            epoch: 2,
        }
    }

    #[test]
    fn a_primary_alone_at_its_epoch_stays() {
        let others = [status("pi", "secondary", false, 1, 90)];
        assert_eq!(judge(&old_primary(100, false), &others), Verdict::Stay);
    }

    #[test]
    fn an_old_primary_that_wrote_nothing_more_follows_the_new_one() {
        let others = [status("pi", "primary", false, 2, 120)];
        assert_eq!(
            judge(&old_primary(100, true), &others),
            follow("pi", Some(100))
        );
        assert_eq!(
            judge(&old_primary(100, false), &others),
            follow("pi", Some(100))
        );
    }

    #[test]
    fn an_old_primary_that_wrote_past_the_promotion_fences_itself_and_waits() {
        let others = [status("pi", "primary", false, 2, 120)];
        assert_eq!(
            judge(&old_primary(105, false), &others),
            Verdict::Fence { epoch: 2 }
        );
        assert_eq!(judge(&old_primary(105, true), &others), Verdict::Stay);
    }

    #[test]
    fn an_old_primary_waits_for_its_secondaries_before_it_follows() {
        let others = [status("pi", "primary", false, 2, 120)];
        let mut own = old_primary(100, true);
        own.secondaries_caught_up = false;
        assert_eq!(judge(&own, &others), Verdict::Stay);
    }

    #[test]
    fn a_newer_epoch_seen_only_on_a_secondary_still_fences() {
        let others = [status("pi", "secondary", false, 2, 120)];
        assert_eq!(
            judge(&old_primary(100, false), &others),
            Verdict::Fence { epoch: 2 }
        );
    }

    #[test]
    fn a_secondary_moves_to_the_new_primary_once_the_old_one_has_nothing_more() {
        let new = status("pi", "primary", false, 2, 120);
        let old = status("n100", "primary", true, 1, 100);
        assert_eq!(
            judge(&secondary("n100", 90), &[new.clone(), old.clone()]),
            Verdict::Stay
        );
        assert_eq!(
            judge(&secondary("n100", 100), &[new.clone(), old]),
            follow("pi", Some(100))
        );
        assert_eq!(
            judge(&secondary("n100", 90), &[new]),
            follow("pi", Some(90)),
            "an unreachable old primary is not waited for"
        );
    }

    #[test]
    fn a_secondary_past_the_promotion_point_loads_a_snapshot() {
        let new = status("pi", "primary", false, 2, 120);
        assert_eq!(judge(&secondary("n100", 104), &[new]), follow("pi", None));
    }

    #[test]
    fn a_secondary_already_following_the_newest_primary_stays() {
        let new = status("pi", "primary", false, 2, 120);
        assert_eq!(judge(&secondary("pi", 90), &[new]), Verdict::Stay);
    }
}
