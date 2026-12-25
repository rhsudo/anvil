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

async fn put_in(a: &Anvil, id: &str, milestone: &Value) -> Value {
    let body = json!({ "id": id, "milestoneId": milestone });
    ok(&a.base, "IssueService/SetIssueMilestone", body).await["issue"].clone()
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
