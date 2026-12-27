use super::*;
use rusqlite::Connection;
struct Fixture {
    _dir: tempfile::TempDir,
    engine: Imports,
    db: Connection,
}
fn source() -> V {
    json!({"authors":["Wang, A.","Ma, J."],"year":"2022","title":"A test","doi":"10.1234/a","journal":"Journal"})
}
fn insert(db: &Connection) -> Result<()> {
    db.execute_batch("INSERT INTO refs VALUES(7,'Wang, A.'||char(13)||'Ma, J.',2022,'A test','10.1234/a','Journal',0)")?;
    Ok(())
}
fn setup() -> Result<Fixture> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().to_owned();
    let lib = root.join("lib.enl");
    File::create_new(&lib)?;
    let path = lib.with_extension("Data").join("sdb/sdb.eni");
    fs::create_dir_all(parent(&path))?;
    let db = Connection::open(path)?;
    db.execute_batch("CREATE TABLE refs(id INTEGER PRIMARY KEY,author TEXT,year TEXT,title TEXT,electronic_resource_number TEXT,secondary_title TEXT,trash_state INTEGER)")?;
    let state = root.join("state");
    fs::create_dir(&state)?;
    Ok(Fixture {
        _dir: dir,
        engine: Imports {
            root,
            lib,
            dir: state,
        },
        db,
    })
}
fn plan(e: &Imports) -> Result<Job> {
    let p = e.preview(&json!([source()]), &V::Null, None, "ris")?;
    e.get(s(&p["token"]))
}
fn no_dialog(_: &V, _: &str) -> Result<V> {
    panic!("Unexpected dialog handler")
}
fn no_send(_: Option<native::Delivery<'_>>) -> Result<V> {
    panic!("Unexpected delivery")
}
fn actual() -> V {
    let mut row = source();
    row["id"] = json!(7);
    row["author"] = json!("Wang");
    row["raw_doi"] = row["doi"].clone();
    row
}
#[test]
fn reuse_doi_query_without_network() -> Result<()> {
    let f = setup()?;
    insert(&f.db)?;
    let e = &f.engine;
    let p = e.preview(
        &V::Null,
        &json!(["10.1234/A", "doi:10.1234/a"]),
        None,
        "ris",
    )?;
    assert_eq!(p["existing"], 1);
    assert_eq!(p["missing"], 0);
    let mut j = e.get(s(&p["token"]))?;
    for _ in 0..2 {
        let v = e.dispatch(&mut j, no_send, no_dialog, 0)?;
        assert_eq!(v["refs"], json!(["#7"]));
        assert_eq!(v["imported"], 0)
    }
    Ok(())
}
#[test]
fn durable_intent_payload_cleanup_and_replay() -> Result<()> {
    let f = setup()?;
    let e = &f.engine;
    let mut j = plan(e)?;
    let t = j.token.clone();
    let v = e.dispatch(
        &mut j,
        |p| {
            if let Some(file) = p {
                assert_eq!(file.sha256, digest(metadata::encode(&[source()], "ris")?));
                assert_eq!(file.records, 1);
                assert_eq!(e.get(&t)?.phase, "pending");
                assert_eq!(metadata::ris(file.path)?, vec![source()]);
                insert(&f.db)?;
                return Ok(json!({"ok":true,"dispatched":true,"endnote_created":"1234"}));
            }
            Ok(json!({"ok":true}))
        },
        no_dialog,
        30,
    )?;
    assert_eq!(v["verified"], true);
    assert_eq!(v["imported"], 1);
    assert!(!j.payload().exists());
    assert_eq!(
        e.dispatch(&mut e.get(&t)?, no_send, no_dialog, 30)?["refs"],
        json!(["#7"])
    );
    Ok(())
}
#[test]
fn transport_failure_then_delayed_verification() -> Result<()> {
    let f = setup()?;
    let e = &f.engine;
    let mut j = plan(e)?;
    let r = e.dispatch(
        &mut j,
        |p| {
            if p.is_none() {
                Ok(json!({"ok":true}))
            } else {
                bail!("lost receipt")
            }
        },
        no_dialog,
        0,
    )?;
    assert_eq!(r["verified"], false);
    assert_eq!(r["next_action"], "verify_import");
    assert!(j.payload().is_file());
    assert_eq!(e.pending()?.len(), 1);
    assert!(e.dispatch(&mut plan(e)?, no_send, no_dialog, 0).is_err());
    insert(&f.db)?;
    let mut retry = e.get(&j.token)?;
    assert_eq!(
        e.dispatch(&mut retry, no_send, no_dialog, 30)?["status"],
        "verified"
    );
    Ok(())
}
#[test]
fn unknown_dialog_is_not_a_success_or_retried() -> Result<()> {
    let f = setup()?;
    let e = &f.engine;
    let mut j = plan(e)?;
    let r = e.dispatch(
        &mut j,
        |p| Ok(json!({"ok":true,"dispatched":p.is_some(),"endnote_created":"1234"})),
        |_, route| {
            assert_eq!(route, "ris");
            Ok(json!({"ok":false,"error":"unknown"}))
        },
        0,
    )?;
    assert_eq!(r["dialogs"]["ok"], false);
    assert_eq!(r["verified"], false);
    assert_eq!(
        e.dispatch(&mut j, no_send, no_dialog, 0)?["verified"],
        false
    );
    Ok(())
}
#[test]
fn change_between_preview_and_send_blocks() -> Result<()> {
    let f = setup()?;
    let e = &f.engine;
    let mut j = plan(e)?;
    insert(&f.db)?;
    assert!(
        e.dispatch(
            &mut j,
            |p| {
                assert!(p.is_none());
                Ok(json!({"ok":true}))
            },
            no_dialog,
            0
        )
        .is_err()
    );
    assert!(!j.payload().exists());
    Ok(())
}
#[test]
fn failed_probe_has_no_payload() -> Result<()> {
    let f = setup()?;
    let e = &f.engine;
    let mut j = plan(e)?;
    assert!(
        e.dispatch(
            &mut j,
            |p| {
                assert!(p.is_none());
                Ok(json!({"ok":false}))
            },
            no_dialog,
            0
        )
        .is_err()
    );
    assert!(!j.payload().exists());
    Ok(())
}
#[test]
fn interrupted_dispatch_never_resubmits() -> Result<()> {
    let f = setup()?;
    let e = &f.engine;
    let mut j = plan(e)?;
    j.phase = "pending".into();
    e.save(&j)?;
    assert_eq!(
        e.dispatch(&mut e.get(&j.token)?, no_send, no_dialog, 0)?["verified"],
        false
    );
    Ok(())
}
#[test]
fn explicitly_unsent_token_is_not_replayed() -> Result<()> {
    let f = setup()?;
    let e = &f.engine;
    let mut j = plan(e)?;
    let r = e.dispatch(
        &mut j,
        |p| Ok(json!({"ok":p.is_none(),"dispatched":false})),
        no_dialog,
        0,
    )?;
    assert_eq!(r["status"], "not_sent");
    assert!(!j.payload().exists());
    assert!(e.dispatch(&mut j, no_send, no_dialog, 0).is_err());
    Ok(())
}
#[test]
fn trashed_rows_are_not_reused() -> Result<()> {
    let f = setup()?;
    insert(&f.db)?;
    f.db.execute_batch("UPDATE refs SET trash_state=1")?;
    assert_eq!(plan(&f.engine)?.missing, vec![0]);
    Ok(())
}
#[test]
fn invalid_token_wrong_library_and_lock() -> Result<()> {
    let f = setup()?;
    let e = &f.engine;
    let mut j = plan(e)?;
    assert!(e.get("../invalid").is_err());
    let _lock = native::lock(&e.dir.join("lock"))?;
    assert!(e.action("verify", &j.token).is_err());
    j.library = e.root.join("another.enl");
    e.save(&j)?;
    assert!(e.get(&j.token).is_err());
    Ok(())
}
#[test]
fn batch_conflicts_block_all_records() -> Result<()> {
    let f = setup()?;
    let e = &f.engine;
    insert(&f.db)?;
    let mut other = source();
    other["year"] = json!("2021");
    let v = e.preview(&json!([other]), &V::Null, None, "ris")?;
    assert_eq!(v["status"], "conflict");
    assert!(v.get("token").is_none());
    assert!(
        e.preview(&json!([source(), other]), &V::Null, None, "ris")
            .is_err()
    );
    Ok(())
}
#[test]
fn new_and_existing_records_keep_source_order() -> Result<()> {
    let f = setup()?;
    let e = &f.engine;
    insert(&f.db)?;
    let mut other = source();
    other["title"] = json!("Other");
    other["doi"] = json!("10.1234/b");
    let path = e.root.join("input.ris");
    fs::write(&path, metadata::encode(&[other.clone(), source()], "ris")?)?;
    let p = e.preview(&V::Null, &V::Null, Some(&path), "enw")?;
    assert_eq!(p["to_import"], json!([other]));
    assert_eq!(p["existing"], 1);
    let mut j = e.get(s(&p["token"]))?;
    let r=e.dispatch(&mut j,|path|{
        if let Some(path)=path{let data=fs::read_to_string(path.path)?;assert!(data.contains("%T Other"));assert!(!data.contains("A test"));
            f.db.execute_batch("INSERT INTO refs SELECT 2,author,year,'Other','10.1234/b',secondary_title,0 FROM refs WHERE id=7")?}
        Ok(json!({"ok":true}))
    },no_dialog,30)?;
    assert_eq!(r["refs"], json!(["#2", "#7"]));
    assert_eq!(r["imported"], 1);
    assert_eq!(r["reused"], 1);
    Ok(())
}
#[test]
fn ambiguity_and_unrelated_id() {
    let mut b = actual();
    b["id"] = json!(8);
    assert_eq!(
        summarize(&[source()], &[actual(), b.clone()], &[], &[])[0]["state"],
        "ambiguous"
    );
    b["doi"] = json!("10.5555/unknown");
    b["title"] = json!("unrelated");
    assert_eq!(
        summarize(&[source()], &[b], &[], &[0])[0]["state"],
        "missing"
    );
    assert_eq!(
        summarize(&[source()], &[actual()], &[7], &[0])[0]["fields"],
        json!(["preexisting_id"])
    )
}
#[test]
fn no_doi_raw_conflict() {
    let mut a = source();
    a["doi"] = json!("");
    let mut b = actual();
    b["doi"] = json!("");
    b["raw_doi"] = json!("bogus");
    assert_eq!(summarize(&[a], &[b], &[], &[])[0]["state"], "mismatch")
}
macro_rules! mismatch{
    ($($test:ident,$key:literal,$value:expr,$expected:literal);+ $(;)?)=>{$(
        #[test]fn $test(){let mut a=actual();a[$key]=json!($value);let v=summarize(&[source()],&[a],&[],&[0]);assert_eq!(v[0]["fields"],json!([$expected]));}
    )+}
}
mismatch! {
    wrong_title,"title","Other","title"; wrong_doi,"doi","10.1111/mismatch","doi"; wrong_year,"year","1989","year";
    wrong_journal,"journal","Other","journal"; wrong_author,"author","Other","author"; author_loss,"authors",["Wang, A."],"author_list";
}

#[test]
fn failed_forwarder_cannot_trigger_dialog_actions() -> Result<()> {
    let f = setup()?;
    let e = &f.engine;
    let mut j = plan(e)?;
    let r = e.dispatch(
        &mut j,
        |p| Ok(json!({"ok":p.is_none(),"dispatched":p.is_some(),"endnote_created":"1234"})),
        no_dialog,
        0,
    )?;
    assert_eq!(r["verified"], false);
    assert_eq!(e.get(&j.token)?.phase, "pending");
    Ok(())
}
#[test]
fn non_windows_project_fails_before_durable_intent() -> Result<()> {
    if !Path::new("/usr/bin/wslpath").is_file() {
        return Ok(());
    }
    let f = setup()?;
    let e = &f.engine;
    let mut j = plan(e)?;
    let err = e
        .dispatch(
            &mut j,
            |p| native::desktop(&e.root, &e.lib, p),
            no_dialog,
            0,
        )
        .unwrap_err();
    assert!(err.to_string().contains("project directory"));
    assert_eq!(e.get(&j.token)?.phase, "preview");
    assert!(!j.payload().exists());
    Ok(())
}

#[test]
fn delivery_requires_complete_records_of_expected_type_and_count() -> Result<()> {
    for route in ["ris", "enw"] {
        let tagged = route == "enw";
        let data = metadata::encode(&[source(), source()], route)?;
        common::validate_batch(&data, tagged, 2)?;
        assert!(common::validate_batch(&data, !tagged, 2).is_err());
        assert!(common::validate_batch(&data, tagged, 1).is_err());
        assert!(common::validate_batch(&data[..data.len() - 4], tagged, 2).is_err());
        let header = if tagged {
            "%0 Journal Article"
        } else {
            "TY  - JOUR"
        };
        assert!(common::validate_batch(format!("{header}\r\n\r\n").as_bytes(), tagged, 1).is_err());
        let altered =
            String::from_utf8(data)?.replace("A test", "A test\r\nL1  - file:///attachment");
        assert!(common::validate_batch(altered.as_bytes(), tagged, 2).is_err());
    }
    Ok(())
}

#[test]
fn altered_delivery_cannot_be_verified_from_matching_rows() -> Result<()> {
    let f = setup()?;
    let e = &f.engine;
    let mut j = plan(e)?;
    let v = e.dispatch(
        &mut j,
        |p| {
            if let Some(batch) = &p {
                insert(&f.db)?;
                fs::write(batch.path, b"changed")?;
            }
            Ok(json!({"ok":true,"dispatched":p.is_some()}))
        },
        no_dialog,
        30,
    )?;
    assert_eq!(v["verified"], false);
    assert!(v.get("refs").is_none());
    assert!(s(&v["error"]).contains("投递文件"));
    assert_eq!(e.get(&j.token)?.phase, "pending");
    assert_eq!(fs::read(j.payload())?, b"changed");
    Ok(())
}
