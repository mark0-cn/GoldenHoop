// Uses the disposable shared PostgreSQL authority from single_authority_roundtrip.
async fn project_storage_check(api: &Router, admin: &str, reader: &str, store: &Store) {
    use sha2::{Digest, Sha256};
    async fn ok(api: &Router, token: &str, path: &str, data: Value) -> Value {
        let (s, v) = call(api, token, Method::POST, path, data).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v
    }
    async fn chunk(api: &Router, token: &str, url: &str, body: &'static str) -> StatusCode {
        let req = Request::builder()
            .method(Method::PUT)
            .uri(url)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .body(Body::from(body))
            .unwrap();
        api.clone().oneshot(req).await.unwrap().status()
    }
    let (s, home) = call(api, admin, Method::GET, "/v1/workflow", Value::Null).await;
    assert_eq!(s, StatusCode::OK, "{home}");
    assert_eq!(home["personal"], store.installation_id().to_string());
    let personal = format!("/v1/workflow/{}", store.installation_id());
    assert_eq!(
        call(
            api,
            reader,
            Method::POST,
            &personal,
            json!({"action":"storage_list"})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let team = ok(
        api,
        admin,
        &personal,
        json!({"action":"project_create","name":"Office 测试"}),
    )
    .await;
    let url = format!("/v1/workflow/{}", team["space"].as_str().unwrap());
    let path = url.as_str();
    let key = store.authenticate_api_key(reader).await.unwrap();
    let granted = ok(
        api,
        admin,
        path,
        json!({"action":"project_share","key_id":key.id,"role":"reader"}),
    )
    .await;
    assert_eq!(
        call(
            api,
            reader,
            Method::POST,
            path,
            json!({"action":"folder_create","path":"denied"})
        )
        .await
        .0,
        FORBIDDEN
    );
    ok(
        api,
        admin,
        path,
        json!({"action":"folder_create","path":"release"}),
    )
    .await;
    let sha = format!("{:x}", Sha256::digest(b"sample"));
    let spec = json!({"action":"upload_start","spec":{"path":"release/hello.txt","size":6,"sha256":sha,"chunks":[sha]}});
    let init = ok(api, admin, path, spec.clone()).await;
    let id = init["upload"].as_str().unwrap();
    assert_eq!(init["missing"], json!([0]));
    let upload = format!("{path}/uploads/{id}/0");
    assert_eq!(
        chunk(api, admin, &upload, "broken").await,
        StatusCode::CONFLICT
    );
    assert_eq!(chunk(api, reader, &upload, "sample").await, FORBIDDEN);
    assert_eq!(
        chunk(api, admin, &upload, "sample").await,
        StatusCode::NO_CONTENT
    );
    let finish = json!({"action":"upload_finish","upload":id});
    let saved = ok(api, admin, path, finish.clone()).await;
    assert_eq!(saved["sha256"], sha);
    assert_eq!(ok(api, admin, path, finish).await["id"], id);
    assert_eq!(
        ok(api, admin, path, spec.clone()).await["missing"],
        json!([])
    );
    assert_eq!(ok(api, admin, &personal, spec).await["missing"], json!([0]));
    let build=ok(api,admin,path,json!({"action":"artifact_publish","file":id,"path":"build/hello.txt","version":"v1","commit":"abc"})).await;
    let req = Request::builder()
        .uri(format!("{path}/files/{}", build["id"].as_str().unwrap()))
        .header(header::AUTHORIZATION, format!("Bearer {reader}"))
        .body(Body::empty())
        .unwrap();
    let res = api.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        &axum::body::to_bytes(res.into_body(), 64).await.unwrap()[..],
        b"sample"
    );
    let index = ok(api, reader, path, json!({"action":"storage_list"})).await;
    assert_eq!(
        (
            index["logical_bytes"].as_u64(),
            index["stored_bytes"].as_u64()
        ),
        (Some(12), Some(6))
    );
    ok(
        api,
        admin,
        path,
        json!({"action":"project_share","member":granted["member"],"role":null}),
    )
    .await;
    assert_eq!(
        call(
            api,
            reader,
            Method::POST,
            path,
            json!({"action":"storage_list"})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let plan = json!({"name":"one","targets":[{"kind":"template","environment":"python"}],"mode":"command","argv":["true"],"inputs":[id]});
    let plan_id = ok(
        api,
        admin,
        path,
        json!({"action":"test_plan_create","plan":plan}),
    )
    .await;
    assert!(plan_id["plan_id"].is_string());
    let issued = ok(
        api,
        admin,
        path,
        json!({"action":"integration_issue","name":"demo","plan_id":plan_id["plan_id"],"hours":1}),
    )
    .await;
    let trigger = issued["token"].as_str().unwrap();
    let isolated_upload=ok(api,trigger,path,json!({"action":"upload_start","spec":{"path":"input.txt","size":6,"sha256":sha,"chunks":[sha]}})).await;
    assert_eq!(isolated_upload["missing"], json!([0]));
    let input = isolated_upload["upload"].as_str().unwrap();
    let ci_end = json!({"action":"upload_finish","upload":input});
    assert_eq!(
        call(api, trigger, Method::POST, path, ci_end.clone())
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        chunk(api, trigger, &format!("{path}/uploads/{input}/0"), "sample").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(ok(api, trigger, path, ci_end).await["sha256"], sha);
    let (code, summary) = call(api, trigger, Method::GET, "/v1/workflow", Value::Null).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(summary["plan_id"], plan_id["plan_id"]);
    for forbidden in [
        json!({"action":"storage_list"}),
        json!({"action":"test_plan_create","plan":plan}),
        json!({"action":"test_run","plan_id":Uuid::new_v4()}),
        json!({"action":"test_run","plan_id":plan_id["plan_id"],"inputs":[id]}),
        json!({"action":"test_results","run":Uuid::new_v4()}),
        json!({"action":"upload_finish","upload":id}),
    ] {
        assert_eq!(
            call(api, trigger, Method::POST, path, forbidden).await.0,
            FORBIDDEN
        )
    }
    assert_eq!(
        call(
            api,
            trigger,
            Method::GET,
            "/v1/sandbox-inventory",
            Value::Null
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    let receipts: i64 =
        sqlx::query_scalar("SELECT count(*) FROM flow_actions WHERE receipt LIKE '%ghwf_%'")
            .fetch_one(&store.development_catalog().unwrap())
            .await
            .unwrap();
    assert_eq!(receipts, 0);
    ok(
        api,
        admin,
        path,
        json!({"action":"integration_revoke","integration":issued["integration"]}),
    )
    .await;
    assert_eq!(
        call(api, trigger, Method::GET, "/v1/workflow", Value::Null)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    let f = ok(
        api,
        admin,
        path,
        json!({"action":"file_move","file":id,"path":"moved.txt"}),
    )
    .await;
    assert_eq!(f["moved"], 1);
    ok(api, admin, path, json!({"action":"file_delete","file":id})).await;
    assert_eq!(
        call(
            api,
            admin,
            Method::POST,
            path,
            json!({"action":"test_run","plan_id":plan_id["plan_id"]})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let bad = json!({"action":"folder_create","path":"../oops"});
    assert!(
        call(api, admin, Method::POST, path, bad)
            .await
            .0
            .is_client_error()
    );
    let history = ok(api, admin, path, json!({"action":"history"})).await;
    assert!(history["items"].as_array().unwrap().len() > 5);
    let copy_path = format!("{path}/copies");
    let copy =
        json!({"file":build["id"],"target_space":store.installation_id(),"path":"copied.txt"});
    let (code, result) = call(api, admin, Method::POST, &copy_path, copy.clone()).await;
    assert_eq!(code, StatusCode::OK, "{result}");
    assert_eq!(result["sha256"], sha);
    assert_ne!(result["id"], build["id"]);
    assert_eq!(
        call(api, reader, Method::POST, &copy_path, copy).await.0,
        StatusCode::NOT_FOUND
    );
    let start = |name: &str| json!({"action":"upload_start","spec":{"path":name,"size":5,"chunks":[format!("{:x}",Sha256::digest(b"equal"))]}});
    let left = ok(api, admin, path, start("parallel-a")).await;
    let right = ok(api, admin, path, start("parallel-b")).await;
    let a = format!("{path}/uploads/{}/0", left["upload"].as_str().unwrap());
    let b = format!("{path}/uploads/{}/0", right["upload"].as_str().unwrap());
    let both = tokio::join!(
        chunk(api, admin, &a, "equal"),
        chunk(api, admin, &b, "equal")
    );
    assert_eq!(both, (StatusCode::NO_CONTENT, StatusCode::NO_CONTENT));
    let (a, b) = tokio::join!(
        ok(
            api,
            admin,
            path,
            json!({"action":"upload_finish","upload":left["upload"]})
        ),
        ok(
            api,
            admin,
            path,
            json!({"action":"upload_finish","upload":right["upload"]})
        )
    );
    assert_ne!(a["id"], b["id"]);
    assert_eq!(a["sha256"], b["sha256"]);
}

// The sender and recipient do not share a team project or a sandbox.
async fn check_direct_sharing(api:&Router,store:&Store,admin:&str,developer:&str,owner:Uuid,outsider:&str){
    use sha2::{Digest,Sha256};
    let source=format!("/v1/workflow/{}",store.installation_id());
    let target=format!("/v1/workflow/{owner}");
    let (s,directory)=call(api,admin,Method::GET,&format!("{source}/share-recipients"),Value::Null).await;
    assert_eq!(s,StatusCode::OK);
    assert!(directory["items"].as_array().unwrap().iter().any(|m|m["id"]==owner.to_string()));
    let sha=format!("{:x}",Sha256::digest(b"unique-data"));
    let (s,upload)=call(api,admin,Method::POST,&source,json!({"action":"upload_start","spec":{
        "path":"personal/demo.txt","size":11,"sha256":sha,"chunks":[sha]}})).await;
    assert_eq!(s,StatusCode::OK);
    let file=upload["upload"].as_str().unwrap();
    let r=Request::builder().method(Method::PUT).uri(format!("{source}/uploads/{file}/0"))
        .header(header::AUTHORIZATION,format!("Bearer {admin}")).header(header::CONTENT_TYPE,"application/octet-stream")
        .body(Body::from("unique-data")).unwrap();
    assert_eq!(api.clone().oneshot(r).await.unwrap().status(),StatusCode::NO_CONTENT);
    let (s,_)=call(api,admin,Method::POST,&source,json!({"action":"upload_finish","upload":file})).await;
    assert_eq!(s,StatusCode::OK);
    let post=json!({"action":"file_share","files":[file],"recipient":owner});
    let (s,g)=call(api,admin,Method::POST,&source,post.clone()).await;
    assert_eq!(s,StatusCode::OK,"{g}");
    assert_eq!(call(api,admin,Method::POST,&source,post).await.1,g);
    let id=g["shares"][0].as_str().unwrap();
    let url=format!("{target}/shares/{id}");
    let (s,inbox)=call(api,developer,Method::GET,&format!("{target}/shares"),Value::Null).await;
    assert_eq!(s,StatusCode::OK);
    assert_eq!(inbox["received"][0]["path"],"demo.txt");
    assert_eq!(inbox["received"][0]["sha256"],sha);
    for (token,path) in [(outsider,url.clone()),(developer,format!("{source}/files/{file}"))]{
        assert_eq!(call(api,token,Method::GET,&path,Value::Null).await.0,StatusCode::NOT_FOUND);
    }
    let r=Request::builder().uri(&url).header(header::AUTHORIZATION,format!("Bearer {developer}")).body(Body::empty()).unwrap();
    let response=api.clone().oneshot(r).await.unwrap();
    assert_eq!(response.status(),StatusCode::OK);
    assert_eq!(&axum::body::to_bytes(response.into_body(),1024).await.unwrap()[..],b"unique-data");
    let save=json!({"action":"share_save","share":id,"path":"kept.txt"});
    let (s,copy)=call(api,developer,Method::POST,&target,save.clone()).await;
    assert_eq!(s,StatusCode::OK,"{copy}");
    assert_eq!(copy["sha256"],sha);
    let revoke=json!({"action":"share_revoke","share":id});
    assert_ne!(call(api,developer,Method::POST,&target,revoke.clone()).await.0,StatusCode::OK);
    assert_eq!(call(api,admin,Method::POST,&source,revoke).await.0,StatusCode::OK);
    assert_eq!(call(api,developer,Method::GET,&url,Value::Null).await.0,StatusCode::NOT_FOUND);
    assert_eq!(call(api,developer,Method::POST,&target,save).await.0,StatusCode::NOT_FOUND);
    assert_eq!(call(api,developer,Method::GET,&format!("{target}/shares"),Value::Null).await.1["received"],json!([]));
    let saved_url=format!("{target}/files/{}",copy["id"].as_str().unwrap());
    assert_eq!(call(api,developer,Method::GET,&saved_url,Value::Null).await.0,StatusCode::OK);
    for (space,token,item) in [(&source,admin,file),(&target,developer,copy["id"].as_str().unwrap())]{
        assert_eq!(call(api,token,Method::POST,space,json!({"action":"file_delete","file":item})).await.0,StatusCode::OK);
    }
}
