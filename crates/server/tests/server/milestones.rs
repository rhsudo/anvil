//! Milestones (new: no donor test): Anvil's own, no repository's, made and edited by the reader, set on an issue by the
//! reader or an agent.

use serde_json::{Value, json};

use crate::issues::{Anvil, checkout, close, new_issue, new_lane, ok, refused, setup, start, tool};

async fn new_milestone(a: &Anvil, name: &str) -> Value {
    let r = ok(
        &a.base,
        "IssueService/CreateMilestone",
        json!({ "name": name }),
    )
    .await;
    r["milestone"]["id"].clone()
}

async fn list(a: &Anvil) -> Vec<Value> {
    let r = ok(&a.base, "IssueService/ListMilestones", json!({})).await;
    r["milestones"].as_array().cloned().unwrap_or_default()
}

fn names(all: &[Value]) -> Vec<&str> {
    all.iter().map(|m| m["name"].as_str().unwrap()).collect()
}

/// `(actor, action, from, to)` of each event of `subject`, oldest first.
async fn events(a: &Anvil, subject: &str, action: &str) -> Vec<(String, String, String, String)> {
    sqlx::query_as(
        "SELECT actor, action, from_json, to_json FROM events \
         WHERE subject = ? AND (? = '' OR action = ?) ORDER BY id",
    )
    .bind(subject)
    .bind(action)
    .bind(action)
    .fetch_all(&a.pool().await)
    .await
    .unwrap()
}

/// A new milestone goes at the end; an empty name, a taken one (any case, beyond ASCII too) and "No milestone" are
/// refused with the reason, a change of its own case is not. The due day is set, changed and cleared, and only a date is
/// taken. A move renumbers from 0. Each change is one event, a refused one none; done of total leaves parked issues out.
#[tokio::test]
async fn milestone_edits_are_checked_and_recorded() {
    let a = setup().await;
    let first = new_milestone(&a, " Été ").await;
    let second = new_milestone(&a, "0.2.0").await;
    let third = new_milestone(&a, "Maintenance").await;
    assert_eq!(names(&list(&a).await), ["Été", "0.2.0", "Maintenance"]);

    let update = |id: &Value, change: Value| {
        let mut body = change;
        body["id"] = id.clone();
        let base = a.base.clone();
        async move { ok(&base, "IssueService/UpdateMilestone", body).await }
    };
    for (name, why) in [
        ("  ", "Name the milestone first."),
        ("ÉTÉ", "already"),
        ("maintenance", "already"),
        ("no MILESTONE", "outside every milestone"),
    ] {
        let r = refused(
            &a.base,
            "IssueService/CreateMilestone",
            json!({ "name": name }),
        )
        .await;
        assert!(r.contains(why), "{name}: {r}");
        let r = refused(
            &a.base,
            "IssueService/UpdateMilestone",
            json!({ "id": second, "name": name }),
        )
        .await;
        assert!(r.contains(why), "{name}: {r}");
    }
    for due in ["soon", "2027-02-30", "12027-01-15"] {
        let r = refused(
            &a.base,
            "IssueService/UpdateMilestone",
            json!({ "id": second, "due": due }),
        )
        .await;
        assert!(r.contains("YYYY-MM-DD"), "{due}: {r}");
    }
    for body in [json!({ "id": second }), json!({ "id": 999, "goal": "x" })] {
        refused(&a.base, "IssueService/UpdateMilestone", body).await;
    }

    update(&first, json!({ "name": "ÉTÉ" })).await;
    update(&first, json!({ "name": "0.1.0" })).await;
    update(&first, json!({ "goal": "# Ship it\n\nMore." })).await;
    update(&first, json!({ "due": "2027-01-15" })).await;
    let r = update(&first, json!({ "due": "2027-01-20" })).await;
    let m = &r["milestones"][0];
    assert_eq!(
        (&m["name"], &m["goal"], &m["due"]),
        (
            &json!("0.1.0"),
            &json!("# Ship it\n\nMore."),
            &json!("2027-01-20")
        )
    );
    let r = update(&first, json!({ "due": "" })).await;
    assert_eq!(r["milestones"][0]["due"], Value::Null, "{r}");
    let r = update(&third, json!({ "position": 0 })).await;
    assert_eq!(
        names(r["milestones"].as_array().unwrap()),
        ["Maintenance", "0.1.0", "0.2.0"]
    );
    update(&third, json!({ "position": 99 })).await;
    let all = list(&a).await;
    assert_eq!(names(&all), ["0.1.0", "0.2.0", "Maintenance"]);
    let places: Vec<i64> = all
        .iter()
        .map(|m| m["position"].as_i64().unwrap_or_default())
        .collect();
    assert_eq!(places, [0, 1, 2]);

    let e = events(&a, "milestone", "").await;
    assert!(e.iter().all(|e| e.0 == "reader"), "{e:?}");
    let actions: Vec<&str> = e.iter().map(|e| e.1.as_str()).collect();
    assert_eq!(
        actions,
        [
            "created", "created", "created", "renamed", "renamed", "goal", "due", "due", "due",
            "moved", "moved"
        ]
    );
    let change = |n: usize| (e[n].2.as_str(), e[n].3.as_str());
    assert_eq!(change(4), ("\"ÉTÉ\"", "\"0.1.0\""));
    assert_eq!(change(6), ("null", "\"2027-01-15\""));
    assert_eq!(change(8), ("\"2027-01-20\"", "null"));

    let work = checkout("");
    for (title, state) in [("Open", ""), ("Done", "closed"), ("Later", "parked")] {
        let id = new_issue(&a.base, work.path(), title).await;
        put_in(&a, &id, &first).await;
        match state {
            "closed" => close(&a.base, &id).await,
            "parked" => {
                let body = json!({ "id": id, "state": "parked", "reason": "Later." });
                ok(&a.base, "IssueService/SetIssueState", body).await;
            }
            _ => {}
        }
    }
    let all = list(&a).await;
    assert_eq!((&all[0]["done"], &all[0]["total"]), (&json!(1), &json!(2)));
    assert_eq!(all[1]["total"], Value::Null);
}

async fn complete(a: &Anvil, id: &Value, completed: bool) -> Vec<Value> {
    let body = json!({ "id": id, "completed": completed });
    let r = ok(&a.base, "IssueService/UpdateMilestone", body).await;
    r["milestones"].as_array().cloned().unwrap_or_default()
}

/// The names of the milestones completed, in the order they come.
fn completed(all: &[Value]) -> Vec<&str> {
    let done = all.iter().filter(|m| !m["completedMs"].is_null());
    done.map(|m| m["name"].as_str().unwrap()).collect()
}

async fn set_state(a: &Anvil, id: &str, state: &str) {
    let body = json!({ "id": id, "state": state, "reason": "Later." });
    ok(&a.base, "IssueService/SetIssueState", body).await;
}

async fn archive(a: &Anvil, id: &str, archived: bool) {
    let rpc = match archived {
        true => "IssueService/ArchiveIssue",
        false => "IssueService/UnarchiveIssue",
    };
    ok(&a.base, rpc, json!({ "id": id })).await;
}

/// Completing is refused while an issue is open or in progress, naming five and how many more, and changes nothing.
/// Parked and archived issues don't hold it back, and neither does having none. No issue changes with it.
#[tokio::test]
async fn a_milestone_with_open_issues_is_not_completed_and_says_which() {
    let a = setup().await;
    let (work, keyless) = (checkout(""), checkout(""));
    let body = json!({ "name": "Notes", "prefix": "NOTE" });
    let project = ok(&a.base, "IssueService/CreateProject", body).await["project"]["id"].clone();
    let body = json!({ "projectId": project, "path": work.path() });
    ok(&a.base, "IssueService/LinkProjectRepo", body).await;
    let m = new_milestone(&a, "0.1.0").await;
    let mut ids = vec![];
    for n in 0..7 {
        // The last one is in a repository with no project: no key, so its title names it.
        let at = if n < 6 { &work } else { &keyless };
        let id = new_issue(&a.base, at.path(), &format!("Issue {n}")).await;
        put_in(&a, &id, &m).await;
        ids.push(id);
    }
    set_state(&a, &ids[6], "in_progress").await;
    let no = || async {
        let body = json!({ "id": m, "completed": true });
        let r = refused(&a.base, "IssueService/UpdateMilestone", body).await;
        assert!(completed(&list(&a).await).is_empty());
        r
    };
    let r = no().await;
    let want = "0.1.0 has 7 open issues: NOTE-1, NOTE-2, NOTE-3, NOTE-4, NOTE-5 and 2 more. Close or park them first.";
    assert!(r.contains(want), "{r}");
    close(&a.base, &ids[0]).await;
    set_state(&a, &ids[1], "parked").await;
    for id in &ids[2..6] {
        archive(&a, id, true).await;
    }
    // In progress holds it back too.
    let r = no().await;
    let want = "0.1.0 has 1 open issue: “Issue 6”. Close or park it first.";
    assert!(r.contains(want), "{r}");
    close(&a.base, &ids[6]).await;
    assert!(completed(&list(&a).await).is_empty(), "never by itself");
    assert_eq!(completed(&complete(&a, &m, true).await), ["0.1.0"]);
    for (id, state) in [(&ids[0], "closed"), (&ids[1], "parked"), (&ids[2], "open")] {
        let r = ok(&a.base, "IssueService/GetIssue", json!({ "id": id })).await;
        assert_eq!(
            (&r["issue"]["state"], &r["issue"]["milestone"]),
            (&json!(state), &json!("0.1.0"))
        );
    }
    let empty = new_milestone(&a, "Empty").await;
    complete(&a, &empty, true).await;
}

/// A completed milestone leaves the order, which stays gapless, and comes after the others, the latest first. It takes no
/// other change until it is reopened, at the end. Each is the reader's event; asking for what is so already is none.
#[tokio::test]
async fn completing_and_reopening_are_recorded_and_keep_the_order() {
    let a = setup().await;
    let mut ids = vec![];
    for name in ["A", "B", "C", "D"] {
        ids.push(new_milestone(&a, name).await);
    }
    let order = |all: &[Value]| -> Vec<(String, i64)> {
        let working = all.iter().filter(|m| m["completedMs"].is_null());
        working
            .map(|m| {
                let name = m["name"].as_str().unwrap().to_owned();
                (name, m["position"].as_i64().unwrap_or_default())
            })
            .collect()
    };
    let placed = |names: &[&str]| -> Vec<(String, i64)> {
        names.iter().map(|n| n.to_string()).zip(0..).collect()
    };
    complete(&a, &ids[1], true).await;
    // Another millisecond: the latest first.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let all = complete(&a, &ids[0], true).await;
    assert_eq!(names(&all), ["C", "D", "A", "B"]);
    assert_eq!(completed(&all), ["A", "B"]);
    assert_eq!(order(&all), placed(&["C", "D"]));
    complete(&a, &ids[0], true).await;

    for change in [
        json!({ "name": "Z" }),
        json!({ "goal": "x" }),
        json!({ "due": "2027-01-15" }),
        json!({ "position": 0 }),
    ] {
        let mut body = change;
        body["id"] = ids[0].clone();
        let r = refused(&a.base, "IssueService/UpdateMilestone", body).await;
        assert!(r.contains("A is completed: reopen it first."), "{r}");
    }
    // Its name stays taken, and a new one goes after the ones in the order.
    let body = json!({ "name": "a" });
    refused(&a.base, "IssueService/CreateMilestone", body).await;
    new_milestone(&a, "E").await;
    assert_eq!(order(&list(&a).await), placed(&["C", "D", "E"]));

    let all = complete(&a, &ids[1], false).await;
    assert_eq!(order(&all), placed(&["C", "D", "E", "B"]));
    assert_eq!(completed(&all), ["A"]);
    complete(&a, &ids[1], false).await;
    let body = json!({ "id": ids[1], "position": 0 });
    let r = ok(&a.base, "IssueService/UpdateMilestone", body).await;
    let all = r["milestones"].as_array().unwrap();
    assert_eq!(order(all), placed(&["B", "C", "D", "E"]));

    let e = events(&a, "milestone", "").await;
    assert!(e.iter().all(|e| e.0 == "reader"), "{e:?}");
    let actions: Vec<&str> = e.iter().skip(4).map(|e| e.1.as_str()).collect();
    assert_eq!(
        actions,
        ["completed", "completed", "created", "reopened", "moved"]
    );
}

async fn put_in(a: &Anvil, id: &str, milestone: &Value) -> Value {
    let body = json!({ "id": id, "milestoneId": milestone });
    ok(&a.base, "IssueService/SetIssueMilestone", body).await["issue"].clone()
}

async fn sql(a: &Anvil, text: &str) {
    sqlx::query(text).execute(&a.pool().await).await.unwrap();
}

/// An issue of a completed milestone that becomes open reopens it, by whoever changed the issue: reopened (by an agent
/// too), unparked, taken out of the archive, or approved with the milestone and then saved. Closing, parking and
/// archiving leave it completed, and so does an archived closed issue's way back.
#[tokio::test]
async fn open_work_reopens_its_completed_milestone() {
    let a = setup().await;
    let work = checkout("");
    let session = start(&a.base, "claude", work.path(), "").await;
    let m = new_milestone(&a, "0.1.0").await;
    let mut ids = vec![];
    for title in ["Closed", "Parked", "Archived", "Approved", "Gone"] {
        let id = new_issue(&a.base, work.path(), title).await;
        put_in(&a, &id, &m).await;
        ids.push(id);
    }
    let [done, parked, away, approved, gone] = &ids[..] else {
        unreachable!()
    };
    close(&a.base, done).await;
    set_state(&a, parked, "parked").await;
    archive(&a, away, true).await;
    close(&a.base, gone).await;
    archive(&a, gone, true).await;
    // As the reader's approval of a proposal leaves it: no state until it is saved.
    let unsaved =
        format!("UPDATE issues SET progress = 'approved', state = NULL WHERE id = '{approved}'");
    sql(&a, &unsaved).await;

    let is = |want: bool, why: &'static str| {
        let a = &a;
        async move { assert_eq!(completed(&list(a).await).len() == 1, want, "{why}") }
    };
    complete(&a, &m, true).await;
    archive(&a, gone, false).await;
    is(true, "a closed issue out of the archive").await;

    set_state(&a, done, "open").await;
    is(false, "reopened").await;
    close(&a.base, done).await;
    is(false, "never completed again by itself").await;
    complete(&a, &m, true).await;

    set_state(&a, parked, "open").await;
    is(false, "unparked").await;
    set_state(&a, parked, "parked").await;
    complete(&a, &m, true).await;

    archive(&a, away, false).await;
    is(false, "out of the archive").await;
    archive(&a, away, true).await;
    complete(&a, &m, true).await;

    ok(&a.base, "IssueService/SaveIssue", json!({ "id": approved })).await;
    is(false, "an approved one saved").await;
    close(&a.base, approved).await;
    complete(&a, &m, true).await;

    let body = json!({ "id": done, "state": "open" });
    tool(&a, &session, "issue_set_state", body).await;
    is(false, "reopened by an agent").await;

    let e = events(&a, "milestone", "reopened").await;
    let who: Vec<&str> = e.iter().map(|e| e.0.as_str()).collect();
    assert_eq!(who, ["reader", "reader", "reader", "reader", "session"]);
}

/// A completed milestone takes no issue, from the reader or an agent, who is told why and offered only the others; its
/// own issues keep it, and are still found by its name. The Overview leaves it out, and its parked issues with it.
#[tokio::test]
async fn a_completed_milestone_takes_no_issue_and_leaves_the_overview() {
    let a = setup().await;
    let work = checkout("");
    let session = start(&a.base, "claude", work.path(), "").await;
    let (old, empty) = (
        new_milestone(&a, "Old").await,
        new_milestone(&a, "Empty").await,
    );
    let kept = new_issue(&a.base, work.path(), "Kept").await;
    put_in(&a, &kept, &old).await;
    set_state(&a, &kept, "parked").await;
    let other = new_issue(&a.base, work.path(), "Other").await;
    let overview = || async {
        let all = crate::stats::stats_at(&a.base, "").await;
        let of = |list: &str, name: &str| -> Vec<String> {
            let rows = all[list].as_array().cloned().unwrap_or_default();
            rows.iter()
                .map(|r| r[name].as_str().unwrap_or_default().to_owned())
                .collect()
        };
        (of("milestones", "name"), of("breakdownMilestone", "label"))
    };
    let (shown, slices) = overview().await;
    assert_eq!(shown, ["Old", "Empty"]);
    assert_eq!(slices, ["", "Old"]);
    complete(&a, &old, true).await;
    let (shown, slices) = overview().await;
    assert_eq!(shown, ["Empty"]);
    assert_eq!(slices, [""]);

    let why = "Old is completed: it takes no issue until the reader reopens it.";
    let body = json!({ "id": other, "milestoneId": old });
    let r = refused(&a.base, "IssueService/SetIssueMilestone", body).await;
    assert!(r.contains(why), "{r}");
    let set = |name: &'static str| {
        let (a, session, other) = (&a, &session, &other);
        let args = json!({ "id": other, "milestone": name });
        async move { tool(a, session, "issue_set_milestone", args).await }
    };
    assert_eq!(set("old").await, why);
    assert_eq!(set("New").await, "No milestone \"New\": Empty.");
    let args = json!({ "type": "work", "title": "Made", "body": "B.", "milestone": "Old" });
    let r = tool(&a, &session, "issue_create", args).await;
    assert!(
        r.contains("Its milestone wasn't set") && r.contains(why),
        "{r}"
    );
    complete(&a, &empty, true).await;
    assert_eq!(
        set("New").await,
        "No milestone \"New\": every one is completed."
    );

    let args = json!({ "milestone": "old" });
    let r = tool(&a, &session, "issue_list", args).await;
    assert!(r.contains("\"Kept\"") && r.contains("milestone Old"), "{r}");
    assert!(!r.contains("\"Made\""), "{r}");
    // It can still leave it.
    assert_eq!(
        put_in(&a, &kept, &json!(0)).await["milestoneId"],
        Value::Null
    );
}

/// Issues of two repositories share a milestone. Each change is one event with the old and new names, setting the same
/// again none, and a later lane change keeps it. On an issue with a lane and priority that isn't ready, neither the
/// reader's nor an agent's milestone marks it ready.
#[tokio::test]
async fn setting_a_milestone_is_recorded_and_never_marks_ready() {
    let a = setup().await;
    let (here, there) = (checkout(""), checkout(""));
    let session = start(&a.base, "claude", here.path(), "").await;
    let (first, second) = (
        new_milestone(&a, "0.1.0").await,
        new_milestone(&a, "0.2.0").await,
    );
    let id = new_issue(&a.base, here.path(), "Mine").await;
    let other = new_issue(&a.base, there.path(), "Elsewhere").await;
    let lane = new_lane(&a.base, here.path(), "Now").await;
    ok(
        &a.base,
        "IssueService/SetIssueLane",
        json!({ "id": id, "laneId": lane, "priority": "high" }),
    )
    .await;
    ok(
        &a.base,
        "IssueService/SetIssueReady",
        json!({ "id": id, "ready": false }),
    )
    .await;

    let i = put_in(&a, &id, &first).await;
    assert_eq!(
        (&i["milestone"], &i["lane"], &i["priority"], &i["ready"]),
        (&json!("0.1.0"), &json!("Now"), &json!("high"), &Value::Null)
    );
    put_in(&a, &id, &first).await;
    tool(
        &a,
        &session,
        "issue_set_milestone",
        json!({ "id": id, "milestone": "0.2.0" }),
    )
    .await;
    // An issue that never had a lane or a priority, in another repository.
    assert_eq!(put_in(&a, &other, &second).await["milestone"], "0.2.0");
    let i = ok(&a.base, "IssueService/GetIssue", json!({ "id": id })).await["issue"].clone();
    assert_eq!(
        (&i["milestone"], &i["ready"]),
        (&json!("0.2.0"), &Value::Null)
    );
    // A lane change keeps it.
    let body = json!({ "id": id, "laneId": 0, "priority": "low" });
    let i = ok(&a.base, "IssueService/SetIssueLane", body).await["issue"].clone();
    assert_eq!(i["milestone"], "0.2.0");
    assert_eq!(put_in(&a, &id, &json!(0)).await["milestoneId"], Value::Null);

    let e: Vec<_> = events(&a, "issue", "milestone").await;
    let e: Vec<(&str, &str, &str)> = e
        .iter()
        .map(|e| (e.0.as_str(), e.2.as_str(), e.3.as_str()))
        .collect();
    let (none, one, two) = (
        r#"{"milestone":""}"#,
        r#"{"milestone":"0.1.0"}"#,
        r#"{"milestone":"0.2.0"}"#,
    );
    assert_eq!(
        e,
        [
            ("reader", none, one),
            ("session", one, two),
            ("reader", none, two),
            ("reader", two, none)
        ]
    );
    refused(
        &a.base,
        "IssueService/SetIssueMilestone",
        json!({ "id": id, "milestoneId": 999 }),
    )
    .await;
}

/// An agent gives a new issue a milestone by name (any case), sets and clears one, and lists by it; find, list and
/// history show it. An unknown name is refused with the milestones there are; with a new issue, the issue is still made
/// and its good lane still set. No tool makes a milestone.
#[tokio::test]
async fn agents_read_and_set_a_milestone_by_name() {
    let a = setup().await;
    let work = checkout("");
    let session = start(&a.base, "claude", work.path(), "").await;
    let call = |name: &'static str, args: Value| {
        let (a, session) = (&a, session.as_str());
        async move { tool(a, session, name, args).await }
    };
    let id_of = |r: &str| r["created: issue ".len()..][..36].to_owned();
    let r = call("issue_list", json!({ "milestone": "0.1.0" })).await;
    assert!(
        r.contains("No milestone \"0.1.0\": there are none yet."),
        "{r}"
    );
    new_milestone(&a, "0.1.0").await;
    new_milestone(&a, "Maintenance").await;
    new_lane(&a.base, work.path(), "Now").await;

    let new = |title: &str, lane: &str, milestone: &str| json!({ "type": "work", "title": title, "body": "B.", "lane": lane, "milestone": milestone });
    let r = call("issue_create", new("Kept", "now", "maintenance")).await;
    assert!(
        r.contains("Lane Now, priority none.") && r.contains("Milestone Maintenance."),
        "{r}"
    );
    let kept = id_of(&r);
    let unknown = "No milestone \"0.3.0\": 0.1.0; Maintenance.";
    let r = call("issue_create", new("Lost", "Now", "0.3.0")).await;
    assert!(
        r.contains("Lane Now, priority none.")
            && r.contains("Its milestone wasn't set")
            && r.contains(unknown),
        "{r}"
    );
    let lost = id_of(&r);
    let r = call("issue_create", new("Astray", "Someday", "0.1.0")).await;
    assert!(
        r.contains("Its lane wasn't set") && r.contains("Milestone 0.1.0."),
        "{r}"
    );
    let r = call("issue_create", new("Neither", "Someday", "0.3.0")).await;
    assert!(
        r.contains("Its lane wasn't set") && r.contains("Its milestone wasn't set"),
        "{r}"
    );

    let r = call(
        "issue_set_milestone",
        json!({ "id": lost, "milestone": "0.3.0" }),
    )
    .await;
    assert_eq!(r, unknown);
    let r = call(
        "issue_set_milestone",
        json!({ "id": lost, "milestone": "0.1.0" }),
    )
    .await;
    assert_eq!(r, "Milestone 0.1.0.");

    let r = call("issue_list", json!({ "milestone": "0.1.0" })).await;
    assert!(
        r.contains("\"Lost\"") && r.contains("; lane Now, milestone 0.1.0") && !r.contains("Kept"),
        "{r}"
    );
    let r = call("issue_list", json!({ "milestone": "0.3.0" })).await;
    assert_eq!(r, unknown);
    let r = call("issue_list", json!({ "milestone": "no milestone" })).await;
    assert!(r.contains("\"Neither\"") && !r.contains("Lost"), "{r}");
    let r = call("issue_find", json!({ "query": "Kept" })).await;
    assert!(r.contains("milestone Maintenance"), "{r}");
    let r = call("issue_history", json!({ "id": kept })).await;
    assert!(r.contains("\nMilestone: Maintenance\n"), "{r}");

    for clear in ["", "No milestone"] {
        call(
            "issue_set_milestone",
            json!({ "id": kept, "milestone": "0.1.0" }),
        )
        .await;
        let r = call(
            "issue_set_milestone",
            json!({ "id": kept, "milestone": clear }),
        )
        .await;
        assert_eq!(r, "Milestone none.");
    }
    let r = call("issue_history", json!({ "id": kept })).await;
    assert!(!r.contains("\nMilestone: "), "{r}");
    assert_eq!(names(&list(&a).await), ["0.1.0", "Maintenance"]);
}
