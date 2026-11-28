//! Measurement DDL only. The production schema belongs to slice 4c.
use super::{MODEL, Result, Value, json, percentile, scale, time};
use crate::sky_bench::hash;
use rusqlite::{Connection, params};
use std::{
    cell::Cell,
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use std::{fs, path::Path, time::Instant};
const DDL: &str = r#"
CREATE TABLE constellations(id INTEGER PRIMARY KEY,path TEXT,type TEXT,title TEXT,hash TEXT,region TEXT);
CREATE TABLE stars(id INTEGER,constellation_id INTEGER,heading TEXT,kind TEXT,text TEXT,text_hash TEXT,state TEXT,author TEXT,originPulse TEXT,lastPulse TEXT,from_generation INTEGER,to_generation INTEGER,PRIMARY KEY(id,from_generation));
CREATE TABLE lines(source_constellation INTEGER,source_star INTEGER,target_constellation INTEGER,type TEXT);
CREATE TABLE star_coordinates(star_id INTEGER,role TEXT,ordinal INTEGER,path TEXT,symbol TEXT,resolved_symbol TEXT,fp TEXT,state TEXT,line INTEGER,verified_at_commit TEXT);
CREATE TABLE star_embeddings(id INTEGER PRIMARY KEY,model TEXT,hash TEXT,vector BLOB);
CREATE TABLE constellation_embeddings(id INTEGER PRIMARY KEY,model TEXT,hash TEXT,vector BLOB);
CREATE VIRTUAL TABLE stars_fts USING fts5(text);
CREATE TABLE sky_metrics(generation INTEGER PRIMARY KEY,project TEXT,branch TEXT,head TEXT,stars INTEGER);
"#;
thread_local! {
    static WAIT_US:Cell<u64>=const{Cell::new(0)};
    static TIMEOUTS:Cell<usize>=const{Cell::new(0)};
    static CONTENTIONS:Cell<usize>=const{Cell::new(0)};
    static CALLBACKS:Cell<usize>=const{Cell::new(0)};
}
fn busy(retries: i32) -> bool {
    CALLBACKS.with(|n| n.set(n.get() + 1));
    if retries == 0 {
        CONTENTIONS.with(|n| n.set(n.get() + 1));
    }
    if retries >= 100 {
        TIMEOUTS.with(|n| n.set(n.get() + 1));
        return false;
    }
    let t = Instant::now();
    thread::sleep(Duration::from_millis(1));
    WAIT_US.with(|n| n.set(n.get() + t.elapsed().as_micros() as u64));
    true
}
fn open(path: &Path) -> Result<Connection> {
    let mut db = Connection::open(path)?;
    db.busy_handler(Some(busy))?;
    Ok(db)
}
fn reset_wait() {
    CALLBACKS.with(|n| n.set(0));
    CONTENTIONS.with(|n| n.set(0));
    WAIT_US.with(|c| c.set(0));
    TIMEOUTS.with(|c| c.set(0));
}
fn stats() -> (u64, usize, usize, usize) {
    (
        WAIT_US.with(Cell::get),
        TIMEOUTS.with(Cell::get),
        CONTENTIONS.with(Cell::get),
        CALLBACKS.with(Cell::get),
    )
}
fn is_busy(e: &rusqlite::Error) -> bool {
    e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
}
fn seed(db: &mut Connection, n: usize) -> Result<()> {
    db.execute_batch(DDL)?;
    let tx = db.transaction()?;
    tx.execute(
        "INSERT INTO sky_metrics VALUES(1,'parcel','main','fixture',?1)",
        [n],
    )?;
    let vector: Vec<_> = (0..768)
        .flat_map(|i| (i as f32 / 768.).to_le_bytes())
        .collect();
    for i in 0..n {
        let note = i / 8;
        if i % 8 == 0 {
            tx.execute(
                "INSERT INTO constellations VALUES(?1,?2,'feature',?2,'fixture','parcel')",
                params![note, format!("features/district{note}")],
            )?;
            tx.execute(
                "INSERT INTO constellation_embeddings VALUES(?1,?2,'fixture',?3)",
                params![note, MODEL, &vector],
            )?;
        }
        let body = scale::synthetic_text(note, i % 8);
        tx.execute("INSERT INTO stars VALUES(?1,?2,'Behavior','behavior',?3,?4,'verified','agent','pulse','pulse',1,NULL)",params![i,note,body,hash(body.as_bytes())])?;
        tx.execute(
            "INSERT INTO star_embeddings VALUES(?1,?2,'fixture',?3)",
            params![i, MODEL, &vector],
        )?;
        tx.execute(
            "INSERT INTO stars_fts(rowid,text) VALUES(?1,?2)",
            params![i, body],
        )?;
        tx.execute("INSERT INTO star_coordinates VALUES(?1,'primary',0,'src/ledger.rs',NULL,NULL,'record.units','verified',?1,'fixture')",[i])?;
        tx.execute(
            "INSERT INTO lines VALUES(?1,?2,?3,'link')",
            params![note, i, (note + 1) % n.div_ceil(8)],
        )?;
    }
    tx.commit()?;
    Ok(())
}
fn read(db: &Connection, id: usize, kind: usize) -> rusqlite::Result<()> {
    match kind {
        0 => {
            db.prepare_cached("SELECT rowid FROM stars_fts WHERE stars_fts MATCH ?1 LIMIT 10")?
                .query_map(["outbound AND reviews"], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
        }
        1 => {
            db.query_row(
                "SELECT text FROM stars WHERE id=?1 AND to_generation IS NULL",
                [id],
                |r| r.get::<_, String>(0),
            )?;
        }
        _ => {
            db.query_row(
                "SELECT vector FROM star_embeddings WHERE id=?1",
                [id],
                |r| r.get::<_, Vec<u8>>(0),
            )?;
        }
    }
    Ok(())
}
fn writer(db: &mut Connection, n: usize, round: usize, count: usize) -> rusqlite::Result<()> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let generation = round + 2;
    for i in 0..count {
        let id = (round * 2000 + i) % n;
        if count == 256 {
            tx.execute(
                "UPDATE star_embeddings SET hash=?2 WHERE id=?1",
                params![id, format!("batch{round}")],
            )?;
        } else {
            tx.execute(
                "UPDATE stars SET to_generation=?2 WHERE id=?1 AND to_generation IS NULL",
                params![id, generation],
            )?;
            tx.execute("INSERT INTO stars SELECT id,constellation_id,heading,kind,text,text_hash,state,author,originPulse,lastPulse,?2,NULL FROM stars WHERE id=?1 AND to_generation=?2",params![id,generation])?;
        }
    }
    if count == 2000 {
        tx.execute(
            "INSERT INTO sky_metrics VALUES(?1,'parcel','main','fixture',?2)",
            params![generation, n],
        )?;
    }
    tx.commit()
}
fn sample(n: usize, mode: &str, repetition: usize) -> Result<Value> {
    let directory = tempfile::tempdir()?;
    let sky = directory.path().join("sky");
    fs::create_dir(&sky)?;
    let path = sky.join("parcel.sqlite");
    let mut db = open(&path)?;
    db.pragma_update(None, "journal_mode", mode)?;
    seed(&mut db, n)?;
    let start = Arc::new(Barrier::new(16));
    let finished = Arc::new(AtomicBool::new(false));
    let mut readers = Vec::new();
    for reader in 0..15 {
        let start = start.clone();
        let finished = finished.clone();
        let db = open(&path)?;
        readers.push(thread::spawn(move || -> Result<_> {
            let mut latency = Vec::new();
            let mut counter = 0;
            reset_wait();
            start.wait();
            while !finished.load(Ordering::Acquire) {
                let clock = Instant::now();
                let result = read(
                    &db,
                    (reader * 193 + counter * 41) % n,
                    (reader + counter) % 3,
                );
                match result {
                    Ok(()) => latency.push(clock.elapsed().as_nanos() as u64),
                    Err(e) if is_busy(&e) => (),
                    Err(e) => return Err(e.into()),
                }
                counter += 1;
                thread::sleep(Duration::from_millis(1));
            }
            Ok((latency, stats()))
        }));
    }
    reset_wait();
    start.wait();
    let begin = Instant::now();
    let mut batches = Vec::new();
    let mut publications = Vec::new();
    let mut schedule = Vec::new();
    let writes = (|| -> Result<()> {
        for round in 0..300 {
            thread::sleep(
                (begin + Duration::from_millis(200 * (round as u64 + 1)))
                    .saturating_duration_since(Instant::now()),
            );
            for &count in if (round + 1) % 25 == 0 {
                &[256, 2000][..]
            } else {
                &[256][..]
            } {
                let clock = Instant::now();
                schedule.push(
                    json!({"rows":count,"scheduled_ms":200*(round+1),"started_ms":time(begin)}),
                );
                loop {
                    match writer(&mut db, n, round, count) {
                        Ok(()) => break,
                        Err(e) if is_busy(&e) && clock.elapsed() < Duration::from_secs(10) => {
                            continue;
                        }
                        Err(e) => return Err(e.into()),
                    }
                }
                if count == 256 {
                    batches.push(time(clock));
                } else {
                    publications.push(time(clock));
                }
            }
        }
        Ok(())
    })();
    let elapsed = begin.elapsed();
    finished.store(true, Ordering::Release);
    let (mut waits, mut timeouts, mut contentions, mut callbacks) = stats();
    let mut raw = Vec::new();
    for handle in readers {
        let (xs, (w, b, c, calls)) = handle.join().map_err(|_| "reader panicked")??;
        callbacks += calls;
        contentions += c;
        raw.extend(xs);
        waits += w;
        timeouts += b;
    }
    writes?;
    let count = raw.len();
    raw.sort_unstable();
    let read_ms = |p: usize| {
        raw.get((count * p).div_ceil(100).saturating_sub(1))
            .map(|ns| *ns as f64 / 1_000_000.)
    };
    let mut frequencies = std::collections::BTreeMap::new();
    for ns in &raw {
        *frequencies.entry(ns).or_insert(0_usize) += 1;
    }
    let mut row = json!({"stars":n,"journal":mode,"round":repetition,"duration_s":elapsed.as_secs_f64(),
        "read_count":count,"read_per_second":count as f64/elapsed.as_secs_f64(),
        "read_p50_ms":read_ms(50),"read_p95_ms":read_ms(95),"read_p99_ms":read_ms(99),
        "busy_handler_activations":callbacks,"contention_episodes":contentions,"busy_timeout_expirations":timeouts,"lock_wait_ms":waits as f64/1000.,
        "write_schedule":schedule,
        "read_latency_ns_histogram":frequencies});
    for (family, measurements) in [("batch", batches), ("publication", publications)] {
        for p in [50, 95, 99] {
            row[format!("{family}_p{p}_ms")] = json!(percentile(&measurements, p));
        }
        row[format!("{family}_count")] = json!(measurements.len());
        row[format!("{family}_ms")] = json!(measurements);
    }
    Ok(row)
}

const MEASURES: &[&str] = &[
    "read_p50_ms",
    "read_p95_ms",
    "read_p99_ms",
    "batch_p50_ms",
    "batch_p95_ms",
    "batch_p99_ms",
    "publication_p50_ms",
    "publication_p95_ms",
    "publication_p99_ms",
    "lock_wait_ms",
    "busy_handler_activations",
    "contention_episodes",
    "busy_timeout_expirations",
    "read_per_second",
];

fn distribution(rounds: &[Value], name: &str) -> Value {
    let mut values: Vec<_> = rounds
        .iter()
        .map(|row| row[name].as_f64().expect("numeric round metric"))
        .collect();
    values.sort_by(f64::total_cmp);
    json!({"min":values[0],"median":values[1],"max":values[2]})
}

fn regression(delta: f64, delete: f64, spread: f64) -> (bool, bool) {
    (delta > 0., delta > delete * 0.1 && delta > spread)
}

#[test]
fn journal_noise_must_exceed_both_thresholds() {
    assert_eq!(regression(10., 100., 0.), (true, false));
    assert_eq!(regression(12., 100., 12.), (true, false));
    assert_eq!(regression(12., 100., 11.), (true, true));
    assert_eq!(regression(1., 0., 0.), (true, true));
}

pub fn run() -> Result<Value> {
    let mut runs = Vec::new();
    let mut comparisons = Vec::new();
    for (size_index, stars) in [5000, 50000].into_iter().enumerate() {
        let mut groups = [Vec::new(), Vec::new()];
        for round in 0..3 {
            for slot in 0..2 {
                let journal = (size_index + round + slot) % 2;
                let mode = ["DELETE", "WAL"][journal];
                let result = sample(stars, mode, round + 1)?;
                groups[journal].push(result);
            }
        }
        let mut metrics = json!({});
        let mut literal = Vec::new();
        let mut tolerant = Vec::new();
        let mut benefit = false;
        for &name in MEASURES.iter().chain(&[
            "read_count",
            "batch_count",
            "publication_count",
            "duration_s",
        ]) {
            let delete = distribution(&groups[0], name);
            let wal = distribution(&groups[1], name);
            let number = |v: &Value, key: &str| v[key].as_f64().unwrap();
            let d = number(&delete, "median");
            let w = number(&wal, "median");
            let spread = (number(&delete, "max") - number(&delete, "min"))
                .max(number(&wal, "max") - number(&wal, "min"));
            if matches!(name, "read_p95_ms" | "lock_wait_ms") && d > 0. && w <= 0.8 * d {
                benefit = true;
            }
            if MEASURES.contains(&name) {
                let delta = if name == "read_per_second" {
                    d - w
                } else {
                    w - d
                };
                let (any, beyond_noise) = regression(delta, d, spread);
                if any {
                    literal.push(name);
                }
                if beyond_noise {
                    tolerant.push(name);
                }
            }
            metrics[name] = json!({"DELETE":delete,"WAL":wal,"within_journal_spread":spread});
        }
        comparisons.push(
            json!({"stars":stars,"metrics":metrics,"benefit_at_least_20_percent":benefit,
            "wal_literal":benefit&&literal.is_empty(),"wal_tolerant":benefit&&tolerant.is_empty(),
            "literal_regressions":literal,"tolerant_regressions":tolerant}),
        );
        for group in groups {
            runs.extend(group);
        }
    }
    let choice = |key: &str| {
        if comparisons.iter().all(|r| r[key] == true) {
            "WAL"
        } else {
            "DELETE"
        }
    };
    Ok(
        json!({"literal":choice("wal_literal"),"tolerant":choice("wal_tolerant"),"comparisons":comparisons,"runs":runs,"final_slice":"4e"}),
    )
}
