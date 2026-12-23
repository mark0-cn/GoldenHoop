async fn check_legacy_image_migration(store: &Store, url: &str) {
    let db = store.development_catalog().unwrap();
    let image = Uuid::new_v4();
    let sha = "3".repeat(64);
    let mut users = [Uuid::new_v4(), Uuid::new_v4()];
    users.sort();
    let before = json!({"sha256":sha,"revision":13,"grants":[
        {"user_id":users[0],"can_use":true,"can_snapshot":true},
        {"user_id":users[1],"can_use":true,"can_snapshot":false}]});
    sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2)")
        .bind(format!("qemu-access-v1.{image}"))
        .bind(before.to_string())
        .execute(&db)
        .await
        .unwrap();
    // API and worker open the same database concurrently during a rollout.
    let (first, second) = tokio::join!(Store::open_postgres(url), Store::open_postgres(url));
    for migrated in [first.unwrap(), second.unwrap()] {
        let acl = migrated.disk_access(image, &sha).await.unwrap();
        assert_eq!(serde_json::to_value(acl).unwrap(), before);
        assert!(
            migrated
                .project_image_references()
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            migrated
                .disk_grant(image, &sha, users[0])
                .await
                .unwrap()
                .is_none()
        );
        migrated.close().await;
    }
    let mut tx = db.begin().await.unwrap();
    assert_eq!(
        Store::revoke_disk_assignments(&mut tx, users[0])
            .await
            .unwrap(),
        1
    );
    tx.commit().await.unwrap();
    let reopened = Store::open_postgres(url).await.unwrap();
    let after = reopened.disk_access(image, &sha).await.unwrap();
    assert_eq!(after.revision, 14);
    assert_eq!(after.grants.len(), 1);
    assert_eq!(after.grants[0].user_id, users[1]);
    reopened.close().await;
}

// Runs against the same disposable PostgreSQL control plane as the browser
// and workflow integration tests. No production projects or images are used.
async fn team_checks(
    api: &Router,
    store: &Store,
    admin: &str,
    dev: &str,
    dev_id: Uuid,
    reader: &str,
    reader_id: Uuid,
) {
    async fn get(api: &Router, user: &str, path: &str) -> Value {
        let (s, b) = call(api, user, Method::GET, path, Value::Null).await;
        assert_eq!(s, StatusCode::OK, "GET {path} {b}");
        b
    }
    async fn post(api: &Router, user: &str, path: &str, v: Value) -> Value {
        let (s, b) = call(api, user, Method::POST, path, v.clone()).await;
        assert_eq!(s, StatusCode::OK, "POST {path} {v} {b}");
        b
    }
    async fn change(api: &Router, user: &str, path: &str, v: Value) -> Value {
        let rev = get(api, user, path).await["revision"].clone();
        post(api, user, path, json!({"revision":rev,"change":v})).await
    }
    // Visibility must not add a membership, change the owner, or expose
    // anyone's private files. Use a different creator than the root token.
    let personal = format!("/v1/workflow/{dev_id}");
    let outside = post(
        api,
        dev,
        &personal,
        json!({"action":"project_create","name":"Team lifecycle"}),
    )
    .await;
    let outside_id = outside["space"].as_str().unwrap();
    let project_path = format!("/v1/workflow/{outside_id}");
    let details_path = format!("{project_path}/team");
    let preview_path = format!("{details_path}/impact");
    let directory = |value: &Value, key: &str| {
        value[key]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == outside_id)
            .cloned()
    };
    post(
        api,
        dev,
        &project_path,
        json!({"action":"folder_create","path":"Private folder"}),
    )
    .await;
    let home = get(api, admin, "/v1/workflow").await;
    let summary = directory(&home, "spaces").unwrap();
    assert_eq!(summary["role"], "platform");
    assert_eq!(summary["team_role"], "platform");
    assert_eq!(summary["owner"], dev_id.to_string());
    assert!(summary["owner_label"].as_str().unwrap().contains('@'));
    assert_eq!(summary["lifecycle"], "active");
    assert!(
        home["spaces"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["id"] != dev_id.to_string())
    );
    assert_eq!(
        directory(&get(api, admin, "/v1/workflow/teams").await, "items").unwrap()["role"],
        "platform"
    );
    assert!(directory(&get(api, reader, "/v1/workflow").await, "spaces").is_none());
    assert!(directory(&get(api, reader, "/v1/workflow/teams").await, "items").is_none());
    assert_eq!(
        call(api, reader, Method::GET, &details_path, Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let info = get(api, admin, &details_path).await;
    assert_eq!(info["role"], "platform");
    assert_eq!(info["manage"], false);
    assert_eq!(info["usage"]["files"], 1);
    assert_eq!(info["members"].as_array().unwrap().len(), 1);
    assert!(info["usage"].get("workspaces").is_none());
    assert!(!info.to_string().contains("Private folder"));
    for action in [
        json!({"action":"storage_list"}),
        json!({"action":"folder_create","path":"not-allowed"}),
    ] {
        assert_eq!(
            call(api, admin, Method::POST, &project_path, action)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        call(
            api,
            admin,
            Method::POST,
            &details_path,
            json!({"revision":info["revision"],"change":{"action":"rename","name":"forbidden"}})
        )
        .await
        .0,
        FORBIDDEN
    );
    let preview = get(api, dev, &preview_path).await;
    change(
        api,
        dev,
        &details_path,
        json!({"action":"archive","impact":preview["impact"]}),
    )
    .await;
    assert_eq!(
        directory(&get(api, admin, "/v1/workflow").await, "spaces").unwrap()["lifecycle"],
        "archived"
    );
    let preview = get(api, dev, &preview_path).await;
    change(
        api,
        dev,
        &details_path,
        json!({"action":"trash","impact":preview["impact"]}),
    )
    .await;
    assert!(directory(&get(api, admin, "/v1/workflow").await, "spaces").is_none());
    let deleted = directory(&get(api, admin, "/v1/workflow/teams").await, "items").unwrap();
    assert_eq!(deleted["state"], "trashed");
    assert_eq!(deleted["role"], "platform");
    assert_eq!(
        call(
            api,
            admin,
            Method::POST,
            &details_path,
            json!({"revision":deleted["revision"],"change":{"action":"restore"}})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert!(directory(&get(api, reader, "/v1/workflow/teams").await, "items").is_none());
    change(api, dev, &details_path, json!({"action":"restore"})).await;
    assert_eq!(
        directory(&get(api, admin, "/v1/workflow").await, "spaces").unwrap()["team_role"],
        "platform"
    );
    assert_eq!(
        directory(&get(api, dev, "/v1/workflow").await, "spaces").unwrap()["team_role"],
        "owner"
    );
    let preview = get(api, dev, &preview_path).await;
    change(
        api,
        dev,
        &details_path,
        json!({"action":"trash","impact":preview["impact"]}),
    )
    .await;

    let self_url = format!("/v1/workflow/{}", store.installation_id());
    let team = post(
        api,
        admin,
        &self_url,
        json!({"action":"project_create","name":"Team lifecycle"}),
    )
    .await;
    let space: Uuid = serde_json::from_value(team["space"].clone()).unwrap();
    let base = format!("/v1/workflow/{space}");
    let url = format!("{base}/team");
    let impact = format!("{url}/impact");
    let rev = get(api, admin, &url).await;
    assert_eq!(rev["role"], "owner");
    assert_eq!(get(api, admin, &impact).await["blocked"], false);
    assert_eq!(
        call(api, reader, Method::GET, &url, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            api,
            admin,
            Method::GET,
            &format!("{self_url}/team/impact"),
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    change(
        api,
        admin,
        &url,
        json!({"action":"member","member":dev_id,"role":"tester"}),
    )
    .await;
    let old = json!({"revision":rev["revision"],"change":{"action":"rename","name":"Stale"}});
    assert_eq!(
        call(api, admin, Method::POST, &url, old).await.0,
        StatusCode::CONFLICT
    );
    let rv = get(api, dev, &url).await;
    assert_eq!(rv["role"], "tester");
    assert_eq!(rv["abilities"]["process_tests"], true);
    assert_eq!(call(api,dev,Method::POST,&url,json!({"revision":rv["revision"],"change":{"action":"member","role":"maintainer","member":dev_id}})).await.0,FORBIDDEN);
    assert_eq!(call(api,admin,Method::POST,&url,json!({"revision":rv["revision"],"change":{"action":"member","role":"tester","member":reader_id}})).await.0,FORBIDDEN);
    change(
        api,
        admin,
        &url,
        json!({"action":"member","role":"reader","member":reader_id}),
    )
    .await;
    change(
        api,
        admin,
        &url,
        json!({"action":"update_policy","external_sharing":false,"run_quota":4}),
    )
    .await;
    let group = change(
        api,
        admin,
        &url,
        json!({"action":"group","label":"QA","members":[dev_id]}),
    )
    .await;
    let db = store.development_catalog().unwrap();
    let test=post(api,admin,&base,json!({"action":"test_plan_create","plan":{"name":"browser handoff","mode":"manual","targets":[{"kind":"template","environment":"python"}]}})).await;
    let submit = post(
        api,
        admin,
        &base,
        json!({"action":"test_submit","plan_id":test["plan_id"],"assignee":dev_id}),
    )
    .await;
    assert_eq!(submit["awaiting"], true);
    let run = submit["run"].as_str().unwrap();
    let pending = get(api, admin, &impact).await;
    assert_eq!(pending["jobs"], 1);
    assert_eq!(pending["blocked"], true);
    let preview = get(api, admin, &url).await;
    let claim = json!({"action":"claim","run":run,"expected_revision":0});
    for user in [admin, reader] {
        assert_eq!(
            call(
                api,
                user,
                Method::POST,
                &url,
                json!({"revision":preview["revision"],"change":claim})
            )
            .await
            .0,
            FORBIDDEN
        );
    }
    // Keep the fixture out of Kubernetes after acceptance. Confirm the
    // scheduler will use only the accepting principal for all new steps.
    sqlx::query("UPDATE flow_steps SET due=$1 WHERE run=$2")
        .bind(i64::MAX)
        .bind(run)
        .execute(&db)
        .await
        .unwrap();
    let accepted = change(api, dev, &url, claim).await;
    assert_eq!(accepted["assignment_revision"], 1);
    let item = post(api, dev, &base, json!({"action":"test_results","run":run})).await;
    assert_eq!(item["submitted_by"], store.installation_id().to_string());
    assert_eq!(item["owner"], dev_id.to_string());
    assert_eq!(item["awaiting"], false);
    let executor: String =
        sqlx::query_scalar("SELECT auth::jsonb->>'actor' FROM flow_runs WHERE id=$1")
            .bind(run)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(executor, dev_id.to_string());
    sqlx::query("UPDATE flow_steps SET state='passed',record=jsonb_set(record::jsonb,'{state}','\"passed\"')::text WHERE run=$1").bind(run).execute(&db).await.unwrap();
    let image = Uuid::new_v4();
    let sha = "1".repeat(64);
    sqlx::query("INSERT INTO flow_images(space,image,sha,label,ceiling) VALUES($1,$2,$3,'Fixture Windows',3)")
        .bind(space.to_string()).bind(image.to_string()).bind(&sha).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO flow_image_permissions(space,image,subject,allowed,denied) VALUES($1,$2,$3,3,0)")
        .bind(space.to_string()).bind(image.to_string()).bind(format!("group:{}",group["group"].as_str().unwrap())).execute(&db).await.unwrap();
    assert!(
        store
            .project_disk_grant(Some(space), image, &sha, dev_id)
            .await
            .unwrap()
            .unwrap()
            .can_snapshot
    );
    assert!(
        store
            .project_disk_grant(Some(space), image, &sha, reader_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .project_disk_grant(Some(Uuid::new_v4()), image, &sha, dev_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .project_disk_grant(Some(space), image, &"2".repeat(64), dev_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .disk_grant(image, &sha, dev_id)
            .await
            .unwrap()
            .is_none()
    );
    let timed = Uuid::new_v4();
    let sid = space.to_string();
    let member = format!("user:{dev_id}");
    sqlx::query("INSERT INTO flow_images(space,image,sha,label,ceiling) VALUES($1,$2,$3,'Second version',15)")
        .bind(&sid).bind(timed.to_string()).bind(&sha).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO flow_image_permissions(space,image,subject,allowed,denied,expires) VALUES($1,$2,'role:tester',9,0,NULL),($1,$2,$3,3,0,$4)")
      .bind(&sid).bind(timed.to_string()).bind(&member).bind(chrono::Utc::now().timestamp_millis()+60000).execute(&db).await.unwrap();
    let matrix = get(api, dev, &url).await;
    assert_eq!(matrix["images"][1]["rights"], 11);
    assert_eq!(matrix["images"][1]["grantable"], 1);
    assert_eq!(matrix["images"][1]["grants"].as_array().unwrap().len(), 2);
    assert_eq!(get(api, admin, &url).await["images"][0]["rights"], 3);
    sqlx::query("UPDATE flow_image_permissions SET denied=15 WHERE space=$1 AND subject=$2")
        .bind(&sid)
        .bind(&member)
        .execute(&db)
        .await
        .unwrap();
    assert!(
        store
            .project_disk_grant(Some(space), timed, &sha, dev_id)
            .await
            .unwrap()
            .is_none()
    );
    sqlx::query("UPDATE flow_image_permissions SET expires=1 WHERE space=$1 AND subject=$2")
        .bind(&sid)
        .bind(&member)
        .execute(&db)
        .await
        .unwrap();
    assert!(
        !store
            .project_disk_grant(Some(space), timed, &sha, dev_id)
            .await
            .unwrap()
            .unwrap()
            .can_snapshot
    );
    let result = get(api, dev, &url).await;
    assert_eq!(result["images"][0]["rights"], 3);
    assert!(result["images"][0].get("grants").is_none());
    let revoke = json!({"action":"authorize","images":[{"id":image,"sha256":sha}],"patches":[{"subject":format!("group:{}",group["group"].as_str().unwrap()),"snapshot":false}]});
    let mut invalid_batch = revoke.clone();
    invalid_batch["images"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":timed,"sha256":"2".repeat(64)}));
    assert_eq!(
        call(
            api,
            admin,
            Method::POST,
            &url,
            json!({"revision":result["revision"],"change":invalid_batch})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert!(
        store
            .project_disk_grant(Some(space), image, &sha, dev_id)
            .await
            .unwrap()
            .unwrap()
            .can_snapshot
    );
    change(api, admin, &url, revoke).await;
    let grant = store
        .project_disk_grant(Some(space), image, &sha, dev_id)
        .await
        .unwrap()
        .unwrap();
    assert!(grant.can_use && !grant.can_snapshot);
    let preview = get(api, admin, &format!("{url}/members/{dev_id}/images")).await;
    assert_eq!(preview["member"], dev_id.to_string());
    assert!(
        preview["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["id"] == image.to_string() && v["rights"] == 1)
    );
    assert_eq!(
        call(
            api,
            reader,
            Method::GET,
            &format!("{url}/members/{dev_id}/images"),
            Value::Null
        )
        .await
        .0,
        FORBIDDEN
    );
    assert!(
        store
            .project_disk_grant(Some(space), image, &sha, store.installation_id())
            .await
            .unwrap()
            .unwrap()
            .can_snapshot
    );
    let draft=change(api,dev,&url,json!({"action":"template","title":"Python QA","expected_version":0,"definition":{"environment":"python","persistence":"files"}})).await;
    assert_eq!(draft["state"], "pending");
    assert_eq!(get(api, reader, &url).await["templates"], json!([]));
    change(
        api,
        admin,
        &url,
        json!({"action":"review_template","template":draft["template"],"version":1,"approve":true}),
    )
    .await;
    assert_eq!(
        get(api, reader, &url).await["templates"][0]["state"],
        "published"
    );
    let offer=change(api,admin,&url,json!({"action":"share","kind":"template","object":draft["template"],"version":1,"recipient":dev_id,"hours":1})).await;
    let shared = format!(
        "/v1/workflow/{dev_id}/received/{}",
        offer["share"].as_str().unwrap()
    );
    assert_eq!(
        get(api, dev, &shared).await["definition"]["environment"],
        "python"
    );
    change(
        api,
        admin,
        &url,
        json!({"action":"revoke","share":offer["share"]}),
    )
    .await;
    assert_eq!(
        call(api, dev, Method::GET, &shared, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    let before = get(api, admin, &impact).await;
    change(
        api,
        admin,
        &url,
        json!({"action":"rename","name":"Release testing"}),
    )
    .await;
    let revision = get(api, admin, &url).await["revision"].clone();
    assert_eq!(
        call(
            api,
            admin,
            Method::POST,
            &url,
            json!({"revision":revision,"change":{"action":"trash","impact":before["impact"]}})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let preview = get(api, admin, &impact).await;
    change(
        api,
        admin,
        &url,
        json!({"action":"archive","impact":preview["impact"]}),
    )
    .await;
    assert_eq!(get(api, dev, &url).await["state"], "archived");
    assert!(
        store
            .project_disk_grant(Some(space), image, &sha, dev_id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        call(
            api,
            admin,
            Method::POST,
            &base,
            json!({"action":"folder_create","path":"inactive"})
        )
        .await
        .0,
        FORBIDDEN
    );
    change(api, admin, &url, json!({"action":"restore"})).await;
    change(
        api,
        admin,
        &url,
        json!({"action":"transfer","member":dev_id}),
    )
    .await;
    assert_eq!(get(api, dev, &url).await["role"], "owner");
    let preview = get(api, dev, &impact).await;
    change(
        api,
        dev,
        &url,
        json!({"action":"trash","impact":preview["impact"]}),
    )
    .await;
    assert_eq!(
        call(api, reader, Method::GET, &url, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            api,
            dev,
            Method::POST,
            &base,
            json!({"action":"storage_list"})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    change(api, dev, &url, json!({"action":"restore"})).await;
    let restored = get(api, dev, &url).await;
    assert_eq!(restored["state"], "active");
    assert_eq!(restored["members"].as_array().unwrap().len(), 1);
    assert_eq!(restored["images"][0]["grants"], json!([]));
    let preview = get(api, dev, &impact).await;
    change(
        api,
        dev,
        &url,
        json!({"action":"trash","impact":preview["impact"]}),
    )
    .await;
}
