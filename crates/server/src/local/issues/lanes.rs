//! Lanes and priorities are Anvil's own: a repository's lanes (named, ordered) and each issue's lane and priority, in
//! `lanes` and `issue_planning`, read and written only by the issues actor. A repository linked to itsaplan maps its
//! lanes onto the project's initiatives; with no itsaplan they work the same.

use anvil_core::local::issue::Priority;

use super::*;
use crate::itsaplan::mirror::Follow;
use crate::proto::anvil::v1::{
    BurnupDay, GetLaneResponse, IssueEvent, Lane, LaneEvent, LaneIssue, LanePerson, LaneProgress,
    LaneStateCount,
};
use anvil_core::lanes::Person;

/// No lane: never a lane's name.
pub const NO_LANE: &str = "No lane";

/// The reader's change to a lane.
pub enum LaneEdit {
    Rename(String),
    /// Its goal statement, markdown.
    Goal(String),
    /// To this place among the repository's shown lanes, from 0.
    Move(i32),
    Archive,
    Restore,
}

impl LaneEdit {
    /// What the change writes to the initiative a lane maps onto: nothing for a move or a restore.
    pub fn itsaplan_patch(&self) -> Option<Value> {
        match self {
            LaneEdit::Rename(name) => Some(json!({ "title": name.trim() })),
            LaneEdit::Goal(goal) => Some(json!({ "description": goal })),
            LaneEdit::Archive => Some(json!({ "status": "completed" })),
            LaneEdit::Move(_) | LaneEdit::Restore => None,
        }
    }
}

/// An event as a lane's page reads it: subject, subject id, then the `IssueEvent` columns.
type EventRow = (String, String, i64, String, String, String, String, String);
type LaneRow = (i64, String, i64, Option<i64>, String, Option<i64>, i64);
const LANE: &str = "id, name, position, itsaplan_id, goal, archived_ms, created_ms";

fn lane_of((id, name, position, itsaplan, goal, archived, created_ms): LaneRow) -> Lane {
    Lane {
        id,
        name,
        position: position as i32,
        itsaplan_initiative_id: itsaplan.unwrap_or_default(),
        goal,
        archived: archived.is_some(),
        created_ms,
        age_ms: (now_ms() - created_ms).max(0),
        ..Default::default()
    }
}

/// The repository a folder is in, as lanes and itsaplan links key it: its main checkout; the folder itself when git
/// can't read it.
pub async fn repo_key(cwd: &str) -> String {
    crate::local::main_checkout(cwd)
        .await
        .unwrap_or_else(|_| cwd.to_owned())
}

/// A priority as text comes in (the wire, an agent's tool): empty for none, else one of `Priority`'s, in any case.
pub fn priority(text: &str) -> Result<Option<Priority>, AppError> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    Priority::parse(text).map(Some).ok_or_else(|| {
        AppError::Invalid(format!(
            "No priority {:?}: {}.",
            text.trim(),
            Priority::ALL.map(Priority::as_str).join(", ")
        ))
    })
}

impl Db {
    /// The repository's lanes, in order, with their progress when `progress`; the archived ones after the others when
    /// `archived`.
    pub(super) async fn lanes(
        &self,
        path: &str,
        archived: bool,
        progress: bool,
    ) -> Result<Vec<Lane>, AppError> {
        let rows: Vec<LaneRow> = sqlx::query_as(&format!(
            "SELECT {LANE} FROM lanes WHERE path = ? AND (? OR archived_ms IS NULL) \
             ORDER BY archived_ms IS NOT NULL, position, id"
        ))
        .bind(path)
        .bind(archived)
        .fetch_all(&self.pool)
        .await?;
        let mut lanes: Vec<Lane> = rows.into_iter().map(lane_of).collect();
        for lane in lanes.iter_mut().filter(|_| progress) {
            self.progress(lane).await?;
        }
        Ok(lanes)
    }

    /// A lane's done of total (its saved issues, not archived or parked), and its lead time once all are done: from
    /// its making to the last close, the start of each issue's last stretch.
    async fn progress(&self, lane: &mut Lane) -> Result<(), AppError> {
        let issues: Vec<(String, Option<String>)> = sqlx::query_as(
            "SELECT i.id, i.state FROM issue_planning p JOIN issues i ON i.id = p.issue_id \
             WHERE p.lane_id = ? AND i.progress IN ('saved', 'filed') AND i.archived_ms IS NULL",
        )
        .bind(lane.id)
        .fetch_all(&self.pool)
        .await?;
        let states: Vec<(String, Option<State>)> = issues
            .into_iter()
            .map(|(id, s)| (id, s.as_deref().and_then(State::parse)))
            .filter(|(_, s)| *s != Some(State::Parked))
            .collect();
        lane.total = states.len() as i32;
        lane.done = states
            .iter()
            .filter(|(_, s)| *s == Some(State::Closed))
            .count() as i32;
        if lane.total == 0 || lane.done < lane.total {
            return Ok(());
        }
        let mut end = 0;
        for (id, _) in &states {
            let changes: Vec<(i64, State)> = self
                .events(id)
                .await?
                .iter()
                .filter_map(|e| Some((e.at_ms, state_of(&e.to_json)?)))
                .collect();
            let stats = anvil_core::stats::stats(&changes, now_ms());
            end = end.max(stats.timeline.last().map_or(0, |t| t.started_ms));
        }
        lane.lead_ms = (end - lane.created_ms).max(0);
        Ok(())
    }

    /// Lane `id`'s page: the lane with its progress, its state and start, its issues with their PRs, the repository's
    /// open issues in no lane, and the activity of the lane and its issues, newest first. Off the loop: it reads git.
    pub(super) async fn lane_page(&self, id: i64) -> Result<GetLaneResponse, AppError> {
        let (path, mut lane) = self.lane_or_refuse(id).await?;
        self.progress(&mut lane).await?;
        const MINE: &str = "SELECT i.id FROM issue_planning p JOIN issues i ON i.id = p.issue_id \
             WHERE p.lane_id = ? AND i.progress IN ('saved', 'filed') AND i.archived_ms IS NULL";
        let ids: Vec<String> = sqlx::query_scalar(&format!(
            "SELECT id FROM issues WHERE id IN ({MINE}) ORDER BY created_ms, id"
        ))
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        let (mut issues, mut states, mut changes, mut per_issue, mut titles) =
            (vec![], vec![], vec![], vec![], HashMap::new());
        for issue_id in &ids {
            let issue = self.issue(issue_id).await?;
            states.extend(State::parse(&issue.state));
            let mine: Vec<(i64, State)> = self
                .events(issue_id)
                .await?
                .iter()
                .filter_map(|e| Some((e.at_ms, state_of(&e.to_json)?)))
                .collect();
            changes.extend(mine.iter().copied());
            per_issue.push(mine);
            titles.insert(issue_id.clone(), issue.title.clone());
            let links = self.links(issue_id).await?;
            issues.push(LaneIssue {
                issue: Some(issue).into(),
                links,
                ..Default::default()
            });
        }
        let rows: Vec<EventRow> =
            sqlx::query_as(&format!(
                "SELECT subject, subject_id, at_ms, actor, actor_ref, action, from_json, to_json FROM events \
                 WHERE (subject = 'issue' AND subject_id IN ({MINE})) OR (subject = 'lane' AND subject_id = ?) \
                 ORDER BY at_ms DESC, id DESC"
            ))
            .bind(id)
            .bind(id.to_string())
            .fetch_all(&self.pool)
            .await?;
        // Who closed or decided its issues, oldest first.
        let acts: Vec<Person> = rows
            .iter()
            .rev()
            .filter(|r| r.0 == Subject::Issue.as_str())
            .filter(|r| {
                r.5 == "decided" || (r.5 == "state" && state_of(&r.7) == Some(State::Closed))
            })
            .filter_map(|r| Person::parse(&r.3, &r.4))
            .collect();
        let events = rows
            .into_iter()
            .map(
                |(subject, subject_id, at_ms, actor, actor_ref, action, from_json, to_json)| {
                    let issue_id = if subject == Subject::Lane.as_str() {
                        String::new()
                    } else {
                        subject_id
                    };
                    LaneEvent {
                        issue_title: titles.get(&issue_id).cloned().unwrap_or_default(),
                        issue_id,
                        event: Some(IssueEvent {
                            at_ms,
                            actor,
                            actor_ref,
                            action,
                            from_json,
                            to_json,
                            ..Default::default()
                        })
                        .into(),
                        ..Default::default()
                    }
                },
            )
            .collect();
        let loose: Vec<(String, String)> = sqlx::query_as(
            "SELECT i.id, i.cwd FROM issues i LEFT JOIN issue_planning p ON p.issue_id = i.id \
             WHERE p.lane_id IS NULL AND i.progress IN ('saved', 'filed') AND i.archived_ms IS NULL \
               AND COALESCE(i.state, '') != ? ORDER BY i.created_ms, i.id",
        )
        .bind(State::Closed.as_str())
        .fetch_all(&self.pool)
        .await?;
        let mut unlaned = vec![];
        for (issue_id, cwd) in loose {
            if repo_key(&cwd).await == path {
                unlaned.push(self.issue(&issue_id).await?);
            }
        }
        let state = anvil_core::lanes::LaneState::of(lane.archived, &states);
        let p = anvil_core::lanes::progress(lane.created_ms, &per_issue, &acts, now_ms());
        let progress = LaneProgress {
            burnup: p
                .burnup
                .iter()
                .map(|d| BurnupDay {
                    day_ms: d.day_ms,
                    scope: d.scope as i32,
                    done: d.done as i32,
                    ..Default::default()
                })
                .collect(),
            per_week: p.per_week.unwrap_or_default(),
            finish_ms: p.finish_ms.unwrap_or_default(),
            states: p
                .states
                .iter()
                .map(|(s, n)| LaneStateCount {
                    state: s.as_str().to_owned(),
                    count: *n as i32,
                    ..Default::default()
                })
                .collect(),
            time: Some(stats_proto(p.time)).into(),
            people: p
                .people
                .iter()
                .map(|(who, n, share)| LanePerson {
                    actor: who.kind().to_owned(),
                    actor_ref: who.reference().to_owned(),
                    count: *n as i32,
                    share: *share,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        Ok(GetLaneResponse {
            path,
            state: state.as_str().to_owned(),
            started_ms: anvil_core::lanes::started(&changes).unwrap_or_default(),
            goal_html: anvil_core::markdown::render(&lane.goal, &Default::default(), 3),
            lane: Some(lane).into(),
            issues,
            unlaned,
            events,
            progress: Some(progress).into(),
            ..Default::default()
        })
    }

    /// The open issues (open or in progress, not archived) in lane `id`.
    async fn open_in(&self, id: i64) -> Result<i64, AppError> {
        Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM issue_planning p JOIN issues i ON i.id = p.issue_id \
             WHERE p.lane_id = ? AND i.state IN (?, ?) AND i.archived_ms IS NULL",
        )
        .bind(id)
        .bind(State::Open.as_str())
        .bind(State::InProgress.as_str())
        .fetch_one(&self.pool)
        .await?)
    }

    /// A lane and its repository.
    async fn lane_at(&self, id: i64) -> Result<Option<(String, Lane)>, AppError> {
        type Row = (
            String,
            i64,
            String,
            i64,
            Option<i64>,
            String,
            Option<i64>,
            i64,
        );
        let row: Option<Row> =
            sqlx::query_as(&format!("SELECT path, {LANE} FROM lanes WHERE id = ?"))
                .bind(id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(
            row.map(|(path, id, name, pos, it, goal, archived, created)| {
                (path, lane_of((id, name, pos, it, goal, archived, created)))
            }),
        )
    }

    /// Another lane of `path` than `except` has the name, in any case, or it is "No lane".
    async fn taken(&self, path: &str, name: &str, except: i64) -> Result<bool, AppError> {
        if name.eq_ignore_ascii_case(NO_LANE) {
            return Ok(true);
        }
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM lanes WHERE path = ? AND name = ? COLLATE NOCASE AND id != ?",
        )
        .bind(path)
        .bind(name)
        .bind(except)
        .fetch_one(&self.pool)
        .await?;
        Ok(n > 0)
    }

    /// A new lane at the end of the repository's, mapped onto `itsaplan` when given; recorded as made by `actor`
    /// when given.
    async fn insert_lane(
        &self,
        actor: Option<&Actor>,
        path: &str,
        name: &str,
        itsaplan: Option<i64>,
    ) -> Result<Lane, AppError> {
        let mut tx = crate::begin(&self.pool).await?;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO lanes (path, name, position, itsaplan_id, created_ms) \
             VALUES (?, ?, (SELECT COALESCE(MAX(position) + 1, 0) FROM lanes WHERE path = ?), ?, ?) RETURNING id",
        )
        .bind(path)
        .bind(name)
        .bind(path)
        .bind(itsaplan)
        .bind(now_ms())
        .fetch_one(&mut *tx)
        .await?;
        if let Some(actor) = actor {
            let change = Change {
                subject: Subject::Lane,
                id: &id.to_string(),
                action: "created",
                from: Value::Null,
                to: json!({ "name": name, "path": path, "itsaplan_id": itsaplan }),
            };
            ledger::record(&mut tx, actor, change).await?;
        }
        self.ledger.commit(tx).await?;
        Ok(self.lane_at(id).await?.map(|(_, l)| l).unwrap_or_default())
    }

    /// `name` as a lane of `path` other than `except` (0: none) can have it, trimmed: empty, "No lane" or a name
    /// another lane has, in any case, is refused with the reason.
    pub(super) async fn lane_name(
        &self,
        path: &str,
        name: &str,
        except: i64,
    ) -> Result<String, AppError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(AppError::Invalid("Name the lane first.".into()));
        }
        if self.taken(path, name, except).await? {
            return Err(AppError::Invalid(if name.eq_ignore_ascii_case(NO_LANE) {
                format!(
                    "{NO_LANE} is how an issue outside every lane shows: name the lane something else."
                )
            } else {
                format!("This repository has a lane {name:?} already.")
            }));
        }
        Ok(name.to_owned())
    }

    /// A new lane by `actor`, mapped onto initiative `itsaplan` when given (made on itsaplan already). `path` is the
    /// repository's key (`repo_key`), resolved off the actor's loop.
    pub(super) async fn create_lane(
        &self,
        actor: &Actor,
        path: &str,
        name: &str,
        itsaplan: Option<i64>,
    ) -> Result<Lane, AppError> {
        let name = self.lane_name(path, name, 0).await?;
        self.insert_lane(Some(actor), path, &name, itsaplan).await
    }

    /// The lane and its repository, or refused.
    pub(super) async fn lane_or_refuse(&self, id: i64) -> Result<(String, Lane), AppError> {
        self.lane_at(id)
            .await?
            .ok_or_else(|| AppError::Invalid(format!("No lane {id}.")))
    }

    /// Refused when `edit` can't be made to `lane` (of `path`): a taken name, open issues, a move of an archived lane.
    /// Checked off the loop before itsaplan is written, and again on it before the write.
    pub(super) async fn check_edit(
        &self,
        path: &str,
        lane: &Lane,
        edit: &LaneEdit,
    ) -> Result<(), AppError> {
        match edit {
            LaneEdit::Rename(name) => self.lane_name(path, name, lane.id).await.map(drop),
            LaneEdit::Move(_) if lane.archived => Err(AppError::Precondition(format!(
                "{} is archived: restore it first.",
                lane.name
            ))),
            LaneEdit::Archive => match self.open_in(lane.id).await? {
                0 => Ok(()),
                n => Err(AppError::Precondition(format!(
                    "{} has {n} open issue{}: close or park {} first.",
                    lane.name,
                    if n == 1 { "" } else { "s" },
                    if n == 1 { "it" } else { "them" },
                ))),
            },
            _ => Ok(()),
        }
    }

    /// The reader's (`actor`'s) change to lane `id`, in one transaction with its event: its repository's key.
    pub(super) async fn edit_lane(
        &self,
        actor: &Actor,
        id: i64,
        edit: &LaneEdit,
    ) -> Result<String, AppError> {
        let (path, lane) = self.lane_or_refuse(id).await?;
        self.check_edit(&path, &lane, edit).await?;
        let mut tx = crate::begin(&self.pool).await?;
        // The repository's shown lanes, then its archived ones, each in order.
        let ids: Vec<(i64, bool)> = sqlx::query_as(
            "SELECT id, archived_ms IS NOT NULL FROM lanes WHERE path = ? \
             ORDER BY archived_ms IS NOT NULL, position, id",
        )
        .bind(&path)
        .fetch_all(&mut *tx)
        .await?;
        let (mut shown, mut archived): (Vec<_>, Vec<_>) = ids.into_iter().partition(|(_, a)| !a);
        let (action, from, to) = match edit {
            LaneEdit::Rename(name) => {
                let name = name.trim();
                sqlx::query("UPDATE lanes SET name = ? WHERE id = ?")
                    .bind(name)
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                ("renamed", json!(lane.name), json!(name))
            }
            LaneEdit::Goal(goal) => {
                sqlx::query("UPDATE lanes SET goal = ? WHERE id = ?")
                    .bind(goal)
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                ("goal", json!(lane.goal), json!(goal))
            }
            LaneEdit::Move(to) => {
                let from = shown.iter().position(|(l, _)| *l == id).unwrap_or_default();
                shown.retain(|(l, _)| *l != id);
                let to = (*to).clamp(0, shown.len() as i32) as usize;
                shown.insert(to, (id, false));
                ("moved", json!(from), json!(to))
            }
            LaneEdit::Archive => {
                sqlx::query("UPDATE lanes SET archived_ms = ? WHERE id = ?")
                    .bind(now_ms())
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                shown.retain(|(l, _)| *l != id);
                archived.insert(0, (id, true));
                ("archived", Value::Null, Value::Null)
            }
            LaneEdit::Restore => {
                sqlx::query("UPDATE lanes SET archived_ms = NULL WHERE id = ?")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                archived.retain(|(l, _)| *l != id);
                shown.push((id, false));
                ("restored", Value::Null, Value::Null)
            }
        };
        // Renumbered from 0 with no gaps: shown lanes first.
        for (n, (lane, _)) in shown.iter().chain(&archived).enumerate() {
            sqlx::query("UPDATE lanes SET position = ? WHERE id = ?")
                .bind(n as i64)
                .bind(lane)
                .execute(&mut *tx)
                .await?;
        }
        let change = Change {
            subject: Subject::Lane,
            id: &id.to_string(),
            action,
            from,
            to,
        };
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await?;
        Ok(path)
    }

    /// The lane initiative `itsaplan` (titled `title`) maps onto in `path`: the one mapped already, else one of the
    /// same name with none, else a new one at the end (" (2)" when the name is taken, or is "No lane").
    pub(super) async fn adopt(
        &self,
        path: &str,
        itsaplan: i64,
        title: &str,
    ) -> Result<Lane, AppError> {
        let found: Option<LaneRow> = sqlx::query_as(&format!(
            "SELECT {LANE} FROM lanes WHERE path = ? AND itsaplan_id = ?"
        ))
        .bind(path)
        .bind(itsaplan)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(l) = found {
            return Ok(lane_of(l));
        }
        let title = title.trim();
        let named: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM lanes WHERE path = ? AND name = ? COLLATE NOCASE AND itsaplan_id IS NULL",
        )
        .bind(path)
        .bind(title)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(id) = named {
            sqlx::query("UPDATE lanes SET itsaplan_id = ? WHERE id = ?")
                .bind(itsaplan)
                .bind(id)
                .execute(&self.pool)
                .await?;
            self.ledger.bump();
            return Ok(self.lane_at(id).await?.map(|(_, l)| l).unwrap_or_default());
        }
        let base = if title.is_empty() {
            "Initiative"
        } else {
            title
        };
        let mut name = base.to_owned();
        let mut n = 2;
        while self.taken(path, &name, 0).await? {
            name = format!("{base} ({n})");
            n += 1;
        }
        self.insert_lane(None, path, &name, Some(itsaplan)).await
    }

    /// The repository an issue's lanes are in: its folder's main checkout; for a folder that's gone, its goal's
    /// repository, else (a filed itsaplan issue) the repository linked to its project; else the folder.
    pub(super) async fn issue_repo(&self, issue: &Issue) -> Result<String, AppError> {
        if let Ok(main) = crate::local::main_checkout(&issue.cwd).await {
            return Ok(main);
        }
        let goal: Option<String> = sqlx::query_scalar("SELECT cwd FROM goals WHERE id = ?")
            .bind(&issue.goal_id)
            .fetch_optional(&self.pool)
            .await?;
        if let Some(cwd) = goal.filter(|c| c != &issue.cwd) {
            return Ok(repo_key(&cwd).await);
        }
        if let Some((prefix, _)) = issue.itsaplan_key.rsplit_once('-') {
            let linked: Option<String> = sqlx::query_scalar(
                "SELECT path FROM itsaplan_links WHERE project_key = ? OR project_key LIKE '%.' || ? \
                 ORDER BY path LIMIT 1",
            )
            .bind(prefix)
            .bind(prefix)
            .fetch_optional(&self.pool)
            .await?;
            if let Some(path) = linked {
                return Ok(path);
            }
        }
        Ok(issue.cwd.clone())
    }

    /// The issue's lane and priority, as kept.
    pub(super) async fn with_planning(&self, issue: &mut Issue) -> Result<(), AppError> {
        let found: Option<(Option<i64>, Option<String>, String)> = sqlx::query_as(
            "SELECT p.lane_id, l.name, p.priority FROM issue_planning p LEFT JOIN lanes l ON l.id = p.lane_id \
             WHERE p.issue_id = ?",
        )
        .bind(&issue.id)
        .fetch_optional(&self.pool)
        .await?;
        if let Some((lane_id, lane, priority)) = found {
            issue.lane_id = lane_id.unwrap_or_default();
            issue.lane = lane.unwrap_or_default();
            issue.priority = Priority::parse(&priority)
                .map(|p| p.as_str().to_owned())
                .unwrap_or_default();
        }
        Ok(())
    }

    /// The lane `lane` (0: none) checked to be the issue's repository's.
    pub(super) async fn lane_for(
        &self,
        issue: &Issue,
        lane: i64,
    ) -> Result<Option<Lane>, AppError> {
        if lane == 0 {
            return Ok(None);
        }
        let (path, found) = self
            .lane_at(lane)
            .await?
            .ok_or_else(|| AppError::Invalid(format!("No lane {lane}.")))?;
        if path != self.issue_repo(issue).await? {
            return Err(AppError::Invalid(format!(
                "Lane {} is another repository's.",
                found.name
            )));
        }
        Ok(Some(found))
    }

    /// Keeps the issue's lane and priority, with a line in its history by `actor` when there is one; nothing when
    /// neither moved.
    pub(super) async fn keep_planning(
        &self,
        actor: Option<&Actor>,
        was: &Issue,
        lane: Option<&Lane>,
        priority: Option<Priority>,
    ) -> Result<(), AppError> {
        let (lane_id, name) = lane.map_or((0, ""), |l| (l.id, l.name.as_str()));
        let priority = priority.map_or("", Priority::as_str);
        if (was.lane_id, was.priority.as_str()) == (lane_id, priority) {
            return Ok(());
        }
        let mut tx = crate::begin(&self.pool).await?;
        sqlx::query(
            "INSERT INTO issue_planning (issue_id, lane_id, priority) VALUES (?, ?, ?) \
             ON CONFLICT (issue_id) DO UPDATE SET lane_id = excluded.lane_id, priority = excluded.priority",
        )
        .bind(&was.id)
        .bind((lane_id != 0).then_some(lane_id))
        .bind(priority)
        .execute(&mut *tx)
        .await?;
        let change = Change {
            subject: Subject::Issue,
            id: &was.id,
            action: "lane",
            from: json!({ "lane": was.lane, "priority": was.priority }),
            to: json!({ "lane": name, "priority": priority }),
        };
        if let Some(actor) = actor {
            ledger::record(&mut tx, actor, change).await?;
        }
        self.ledger.commit(tx).await
    }

    /// Sets an issue's lane (0: none) and priority: a filed itsaplan issue's on itsaplan first (an unmapped lane as no
    /// initiative), then kept.
    pub(super) async fn set_lane(
        &self,
        actor: &Actor,
        id: &str,
        lane: i64,
        priority: Option<Priority>,
    ) -> Result<Issue, AppError> {
        let issue = self.issue(id).await?;
        let lane = self.lane_for(&issue, lane).await?;
        if issue.itsaplan_id != 0 {
            let to = itsaplan_lane(lane.as_ref(), priority);
            let rev = crate::itsaplan::Itsaplan::new(self.pool.clone())
                .set_lane(issue.itsaplan_id, &to)
                .await?;
            sqlx::query(
                "UPDATE itsaplan_issues SET lane_id = ?, lane = ?, priority = ?, rev = ? WHERE issue_id = ?",
            )
            .bind(to.id)
            .bind(&to.title)
            .bind(&to.priority)
            .bind(rev)
            .bind(id)
            .execute(&self.pool)
            .await?;
        }
        self.keep_planning(Some(actor), &issue, lane.as_ref(), priority)
            .await?;
        // The reader's lane and priority groom it; an agent's never do.
        if *actor == Actor::Reader && lane.is_some() && priority.is_some() {
            let mut tx = crate::begin(&self.pool).await?;
            super::groom(&mut tx, id, Grooming::LanePriority).await?;
            self.ledger.commit(tx).await?;
        }
        self.issue(id).await
    }

    /// Each initiative of the project linked to `path` as a lane (`adopt`).
    pub(super) async fn adopt_all(
        &self,
        path: &str,
        initiatives: &[(i64, String)],
    ) -> Result<(), AppError> {
        for (id, title) in initiatives {
            self.adopt(path, *id, title).await?;
        }
        Ok(())
    }

    /// A filed itsaplan issue's Anvil issue follows its lane and priority as itsaplan has them: an initiative becomes
    /// its lane (mapped, or adopted); no initiative clears only a lane that maps onto one, so an Anvil-only lane stays.
    /// `line`, when given, goes in its history.
    ///
    /// Off the loop (it reads git): the Anvil issue and, with an initiative, the repository its lanes are in.
    pub(super) async fn follow_where(
        &self,
        f: &Follow,
    ) -> Result<Option<(String, Option<String>)>, AppError> {
        let found: Option<String> =
            sqlx::query_scalar("SELECT issue_id FROM itsaplan_issues WHERE itsaplan_id = ?")
                .bind(f.itsaplan_id)
                .fetch_optional(&self.pool)
                .await?;
        let Some(id) = found else { return Ok(None) };
        let path = match f.initiative {
            Some(_) => Some(self.issue_repo(&self.issue(&id).await?).await?),
            None => None,
        };
        Ok(Some((id, path)))
    }

    /// On the loop, with no git: issue `id` (in repository `path`) follows `f`.
    pub(super) async fn follow(
        &self,
        id: &str,
        path: Option<&str>,
        f: Follow,
    ) -> Result<(), AppError> {
        let mut issue = Issue {
            id: id.to_owned(),
            ..Default::default()
        };
        self.with_planning(&mut issue).await?;
        let lane = match (&f.initiative, path) {
            (Some((initiative, title)), Some(path)) => {
                Some(self.adopt(path, *initiative, title).await?)
            }
            (Some(_), None) => return Ok(()),
            (None, _) => self
                .lane_at(issue.lane_id)
                .await?
                .map(|(_, l)| l)
                .filter(|l| l.itsaplan_initiative_id == 0),
        };
        self.keep_planning(None, &issue, lane.as_ref(), f.priority)
            .await?;
        let Some(line) = f.line else { return Ok(()) };
        let mut tx = crate::begin(&self.pool).await?;
        let change = Change {
            subject: Subject::Issue,
            id,
            action: "itsaplan",
            from: Value::Null,
            to: line,
        };
        ledger::record(&mut tx, &Actor::System("itsaplan"), change).await?;
        self.ledger.commit(tx).await
    }

    /// The lanes and priorities kept before Anvil had its own (an itsaplan issue's, else one set for its filing), for
    /// each issue that has none kept yet: insert-only, so a lane changed or cleared since is never overwritten. Lanes are
    /// made in their names' order, not the issues'.
    pub(super) async fn backfill_lanes(&self) -> Result<(), AppError> {
        let mut rows: Vec<(String, i64, String, String)> = sqlx::query_as(
            "SELECT i.id, \
               CASE WHEN t.issue_id IS NOT NULL THEN t.lane_id ELSE l.lane_id END AS lane_id, \
               CASE WHEN t.issue_id IS NOT NULL THEN t.lane ELSE l.lane END AS lane, \
               CASE WHEN t.issue_id IS NOT NULL THEN t.priority ELSE l.priority END AS priority \
             FROM issues i LEFT JOIN itsaplan_issues t ON t.issue_id = i.id \
               LEFT JOIN issue_lanes l ON l.issue_id = i.id \
             WHERE NOT EXISTS (SELECT 1 FROM issue_planning p WHERE p.issue_id = i.id) \
               AND (t.issue_id IS NOT NULL OR l.issue_id IS NOT NULL)",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.sort_by(|a, b| anvil_core::collate::natural_cmp(&a.2, &b.2));
        for (id, initiative, title, priority) in rows {
            let priority = Priority::parse(&priority);
            if initiative == 0 && priority.is_none() {
                continue;
            }
            let lane = if initiative == 0 {
                None
            } else {
                let issue = self.issue(&id).await?;
                let path = self.issue_repo(&issue).await?;
                Some(self.adopt(&path, initiative, &title).await?.id)
            };
            sqlx::query(
                "INSERT INTO issue_planning (issue_id, lane_id, priority) VALUES (?, ?, ?) \
                 ON CONFLICT (issue_id) DO NOTHING",
            )
            .bind(&id)
            .bind(lane)
            .bind(priority.map_or("", Priority::as_str))
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }
}

/// The lane and priority as itsaplan takes them: an unmapped lane (or none) is no initiative.
pub(super) fn itsaplan_lane(
    lane: Option<&Lane>,
    priority: Option<Priority>,
) -> crate::itsaplan::host::Lane {
    let (id, title) = lane
        .filter(|l| l.itsaplan_initiative_id != 0)
        .map_or((0, String::new()), |l| {
            (l.itsaplan_initiative_id, l.name.clone())
        });
    crate::itsaplan::host::Lane {
        id,
        title,
        priority: priority.map_or("", Priority::as_str).to_owned(),
    }
}

/// The initiatives of itsaplan project `project`, adopted as repository `path`'s lanes by the issues actor, in at most
/// `wait`; nothing when itsaplan isn't signed in. Runs off the actor's loop. A read that fails leaves the lanes as kept
/// and is logged.
pub(super) async fn pull_initiatives(
    pool: SqlitePool,
    me: Handle<IssuesServer>,
    path: String,
    project: String,
    wait: std::time::Duration,
) {
    let pull = async {
        let itsaplan = crate::itsaplan::Itsaplan::new(pool);
        match itsaplan.ready().await {
            Err(AppError::Precondition(_)) => return Ok(()),
            signed_in => signed_in?,
        }
        let list = itsaplan.initiatives(&project).await?;
        me.send(issue::AdoptInitiatives(path.clone(), list))
            .await
            .map_err(down)?
    };
    match tokio::time::timeout(wait, pull).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => eprintln!("anvil: reading {project}'s initiatives for {path}: {e:?}"),
        Err(_) => eprintln!("anvil: {project}'s initiatives for {path} took over {wait:?}"),
    }
}
