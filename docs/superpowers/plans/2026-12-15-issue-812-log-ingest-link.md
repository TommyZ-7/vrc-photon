# #812 ログ取り込み追いつき前の紐付け防止 実装計画

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 未読ログが残っている間と、終了時刻未確定セッションの取り込み済み時刻範囲を超える写真について、撮影情報の付与を延期し、ログが追いついた後に撮影時点のセッションへ正しく紐付ける。

**Architecture:** `sessions.observed_until` に取り込み済みの最新ログ時刻を保存し、`LogIngestor` がタイムスタンプ付き行ごとに更新する。リンカーは終了時刻未確定セッションで `captured_at_utc > observed_until` の写真を `Deferred` として扱い、バックオフを消費させずに XMP フォールバックも抑止する。デーモンの `link_unlinked` は最新ログの実サイズと `last_offset` が一致するまで実行しない。すべての子タスクは TDD で進める。

**Tech Stack:** Rust stable (edition 2024), SQLite/rusqlite, 既存の `cargo test`。

**Spec:** `docs/superpowers/specs/2026-12-15-issue-812-log-ingest-link-design.md`

## Global Constraints

- スキーマ v1 は凍結。migration v2 を追加して `sessions.observed_until INTEGER` を追加する。
- `Deferred` は失敗ではない。`record_link_attempt` を呼ばず、`link_attempts` / `link_next_retry_at` を変更しない。
- `Deferred` の写真には `photo_context` を書かない（XMP のみのリンクも書かない）。
- 既存 DB や手動作成セッションで `observed_until` が NULL の場合は従来どおり紐付ける。
- 1回のログ読み取り上限とチャンク分割は変更しない。
- `docs/` の更新は別の docs PR で行い、実装 PR に混ぜない。

## Review Focus

- 末尾が不完全な行（改行未満）の間は `last_offset < file size` となり、紐付けが延期されること。
- ログファイル切り詰めで `last_offset > file size` の間も紐付けが延期され、再読み込み後に追いつくこと。
- `Deferred` の写真に XMP があり、かつ XMP のみのリンクを書かず未紐付けのまま残ること。
- `observed_until` が NULL の旧データ・手動作成セッションでは従来どおり紐付くこと。
- バイト上限を超える大きな未読ログでも、複数回の取り込みで追いつき各写真が撮影時点のセッションへ紐付くこと。

---

### Task 1: `sessions.observed_until` の migration v2 と DB アクセサ

**Files:**
- Modify: `crates/core/src/db/schema.rs`
- Modify: `crates/core/src/db/world_names.rs`
- Test: `crates/core/src/db/tests.rs`

**Interfaces:**
- Produces: `SCHEMA_VERSION = 2`、migration v2 `ALTER TABLE sessions ADD COLUMN observed_until INTEGER;`
- Produces:
  - `pub fn update_session_observed_until(&self, session_id: i64, timestamp: i64) -> Result<()>`
  - `pub fn session_observed_until(&self, session_id: i64) -> Result<Option<i64>>`

- [x] **Step 1: 失敗する DB テストを書く**

`crates/core/src/db/tests.rs` に追加する。

```rust
#[test]
fn session_observed_until_updates_monotonically() {
    let db = Db::open_in_memory().unwrap();
    let world = db.upsert_world("wrld_test", None, None).unwrap();
    let session = db.create_session("log.txt", 100, world, None).unwrap();

    assert_eq!(db.session_observed_until(session).unwrap(), None);
    db.update_session_observed_until(session, 120).unwrap();
    assert_eq!(db.session_observed_until(session).unwrap(), Some(120));
    db.update_session_observed_until(session, 110).unwrap();
    assert_eq!(db.session_observed_until(session).unwrap(), Some(120));
    db.update_session_observed_until(session, 150).unwrap();
    assert_eq!(db.session_observed_until(session).unwrap(), Some(150));
}
```

既存の `fresh_database_is_initialized_to_v1` を `fresh_database_is_initialized_to_current_schema` に改め、`user_version == SCHEMA_VERSION`、`schema_migrations` が `vec![1, 2]` になることを検証する。また v1 スキーマ相当の DB を開くと v2 へ移行されることを、既存の migration テスト方式に合わせて検証する。

- [x] **Step 2: テストを実行して失敗を確認する**

Run: `cargo test -p vrc-photon-core session_observed_until_updates_monotonically fresh_database_is_initialized_to_current_schema`
Expected: メソッド未定義またはバージョン不一致で FAIL。

- [x] **Step 3: migration と DB メソッドを実装する**

`schema.rs`:
- `SCHEMA_VERSION = 2`
- `MIGRATIONS` に `Migration { version: 2, sql: "ALTER TABLE sessions ADD COLUMN observed_until INTEGER;" }` を追加。

`world_names.rs` の `impl Db`:
- `update_session_observed_until`: `observed_until IS NULL OR observed_until < ?1` のとき `?1` へ更新する。revision bump は行わない。
- `session_observed_until`: `SELECT observed_until FROM sessions WHERE id = ?1` を `.optional()` で返す。
- `create_session` は既存 INSERT のまま（`observed_until` は NULL）。

- [x] **Step 4: テストを実行して通過を確認する**

Run: `cargo test -p vrc-photon-core session_observed_until_updates_monotonically fresh_database_is_initialized_to_current_schema`
Expected: PASS。`cargo test -p vrc-photon-core migration` も PASS。

- [x] **Step 5: コミット**

```bash
git add crates/core/src/db/schema.rs crates/core/src/db/world_names.rs crates/core/src/db/tests.rs
git commit -m "feat(core): add session observed_until migration"
```

---

### Task 2: `LogIngestor` がタイムスタンプ付き行で `observed_until` を進める

**Files:**
- Modify: `crates/core/src/log_parser.rs`
- Test: `crates/core/src/log_parser.rs`（module tests）

**Interfaces:**
- Consumes: `Db::update_session_observed_until`（Task 1）
- Produces: `LogIngestor::ingest_line` の既存シグネチャは維持し、内部で現在セッションの `observed_until` を更新する。
- Produces（module-private helper）: 行頭タイムスタンプをイベント種別に関係なく取り出す関数。名前は実装時に一意なら任意（例: `parse_line_timestamp`）。

- [x] **Step 1: 失敗するログパーサテストを書く**

`log_parser.rs` の `mod tests` に追加する。

```rust
#[test]
fn timestamped_lines_advance_the_open_session_observed_until() {
    let db = Db::open_in_memory().unwrap();
    let mut ingestor = LogIngestor::new("log.txt");
    ingestor.ingest_line(&db, JOIN).unwrap();
    let session = ingestor.session_id().unwrap();
    let joined = parse_line(JOIN).unwrap().timestamp_utc();
    assert_eq!(db.session_observed_until(session).unwrap(), Some(joined));

    let later = "2026.10.21 21:23:25 Debug      -  [Behaviour] unrelated event";
    assert!(!ingestor.ingest_line(&db, later).unwrap());
    let later_at = parse_line(&format!(
        "2026.10.21 21:23:25 Debug      -  [Behaviour] OnPlayerJoined X (usr_x)"
    ))
    .unwrap()
    .timestamp_utc();
    assert_eq!(db.session_observed_until(session).unwrap(), Some(later_at));

    ingestor.ingest_line(&db, P1).unwrap();
    assert_eq!(
        db.session_observed_until(session).unwrap(),
        Some(joined.max(later_at))
    );
}

#[test]
fn world_join_starts_new_session_observed_range_at_join_time() {
    let db = Db::open_in_memory().unwrap();
    let mut ingestor = LogIngestor::new("log.txt");
    ingestor.ingest_line(&db, JOIN).unwrap();
    let first = ingestor.session_id().unwrap();
    let second_join = "2026.10.21 21:24:12 Debug      -  [Behaviour] Joining wrld_next:999~region(jp)";
    ingestor.ingest_line(&db, second_join).unwrap();
    let second = ingestor.session_id().unwrap();
    assert_ne!(first, second);
    assert_eq!(
        db.session_observed_until(second).unwrap(),
        Some(parse_line(second_join).unwrap().timestamp_utc())
    );
}
```

- [x] **Step 2: テストを実行して失敗を確認する**

Run: `cargo test -p vrc-photon-core timestamped_lines_advance_the_open_session_observed_until world_join_starts_new_session_observed_range_at_join_time`
Expected: `observed_until` が None のままのため FAIL。

- [x] **Step 3: `LogIngestor::ingest_line` を実装する**

`parse_line` の行頭日時解析を共通化し、イベント認識の有無に関係なく `Option<i64>` の行タイムスタンプを取得する。`ingest_line` はイベントを `apply` した後、現在の `session_id` と行タイムスタンプが両方あれば `db.update_session_observed_until(session_id, timestamp)` を呼ぶ。`WorldLeave` でセッションが消えた場合は更新しない。既存の戻り値（認識イベントなら true）は維持する。

- [x] **Step 4: テストを実行して通過を確認する**

Run: `cargo test -p vrc-photon-core log_parser`
Expected: PASS。

- [x] **Step 5: コミット**

```bash
git add crates/core/src/log_parser.rs
git commit -m "feat(core): track ingested log range on open sessions"
```

---

### Task 3: リンカーの延期判定とバックオフ非消費

**Files:**
- Modify: `crates/core/src/linker.rs`
- Test: `crates/core/src/linker.rs`（module tests）

**Interfaces:**
- Consumes: `Db::session_observed_until`（Task 1）
- Produces:
  - `pub enum LinkOutcome { Linked, NotLinked, Deferred }`
  - `pub fn link_photo_with_xmp_outcome(db: &Db, photo: &Photo, xmp: Option<XmpMetadata>, estimated_enabled: bool) -> Result<LinkOutcome>`
  - 既存の `link_photo` / `link_photo_with_xmp` / `link_photo_by_id` の `Result<bool>` シグネチャは維持（`Linked` のときだけ true）。
- Produces: `relink_unlinked` は `Deferred` で `record_link_attempt` を呼ばない。

- [x] **Step 1: 失敗するリンカーテストを書く**

`linker.rs` の `mod tests` に追加する。補助として `LogIngestor` で join と後続行を読み、`db.update_session_observed_until` で範囲を固定する。

```rust
#[test]
fn defers_photo_beyond_an_open_sessions_ingested_range() {
    let db = Db::open_in_memory().unwrap();
    let mut ingestor = LogIngestor::new("log.txt");
    for line in [
        "2026.10.21 21:23:12 Debug      -  [Behaviour] Joining wrld_test:12345~region(jp)",
        "2026.10.21 21:24:00 Debug      -  [Behaviour] unrelated event",
    ] {
        ingestor.ingest_line(&db, line).unwrap();
    }
    let photo_id = insert_photo(&db, ts_at("21:24:30"));
    let photo = db.photo_by_id(photo_id).unwrap().unwrap();
    let xmp = Some(XmpMetadata {
        world_name: Some("XMP World".to_string()),
        world_id: Some("wrld_xmp".to_string()),
        author: None,
    });

    let outcome = link_photo_with_xmp_outcome(&db, &photo, xmp, true).unwrap();
    assert_eq!(outcome, LinkOutcome::Deferred);
    assert!(db.photo_context(photo_id).unwrap().is_none());
    assert_eq!(link_state(&db, photo_id), (0, None));
}

#[test]
fn links_photo_within_an_open_sessions_ingested_range() {
    let db = Db::open_in_memory().unwrap();
    let mut ingestor = LogIngestor::new("log.txt");
    for line in [
        "2026.10.21 21:23:12 Debug      -  [Behaviour] Joining wrld_test:12345~region(jp)",
        "2026.10.21 21:24:00 Debug      -  [Behaviour] unrelated event",
    ] {
        ingestor.ingest_line(&db, line).unwrap();
    }
    let photo_id = insert_photo(&db, ts_at("21:23:30"));
    let photo = db.photo_by_id(photo_id).unwrap().unwrap();

    let outcome = link_photo_with_xmp_outcome(&db, &photo, None, true).unwrap();
    assert_eq!(outcome, LinkOutcome::Linked);
    assert!(db.photo_context(photo_id).unwrap().is_some());
}

#[test]
fn a_null_observed_until_keeps_legacy_open_session_linking() {
    let db = Db::open_in_memory().unwrap();
    let world = db.upsert_world("wrld_test", None, None).unwrap();
    db.create_session("log.txt", 1_700_000_000, world, None)
        .unwrap();
    let photo_id = insert_photo(&db, 1_700_000_001);
    let photo = db.photo_by_id(photo_id).unwrap().unwrap();
    assert!(link_photo(&db, &photo).unwrap());
    assert!(db.photo_context(photo_id).unwrap().is_some());
}

#[test]
fn relink_unlinked_does_not_back_off_a_deferred_photo() {
    let db = Db::open_in_memory().unwrap();
    let mut ingestor = LogIngestor::new("log.txt");
    ingestor
        .ingest_line(
            &db,
            "2026.10.21 21:23:12 Debug      -  [Behaviour] Joining wrld_test:12345~region(jp)",
        )
        .unwrap();
    let photo_id = insert_photo(&db, ts_at("21:24:30"));

    assert_eq!(relink_unlinked(&db, 10).unwrap(), 0);
    assert_eq!(link_state(&db, photo_id), (0, None));
}
```

- [x] **Step 2: テストを実行して失敗を確認する**

Run: `cargo test -p vrc-photon-core defers_photo_beyond_an_open_sessions_ingested_range links_photo_within_an_open_sessions_ingested_range relink_unlinked_does_not_back_off_a_deferred_photo`
Expected: `LinkOutcome` 未定義、または延期されず紐付いて FAIL。

- [x] **Step 3: リンカーを実装する**

- `LinkOutcome` を定義する。
- `link_photo` / `link_photo_with_xmp` は既存シグネチャのまま `link_photo_with_xmp_outcome` を呼び、`Linked` のみ true を返す。
- `link_photo_with_xmp_outcome` は `session_at` の直後、セッションが `ended_at.is_none()` かつ `db.session_observed_until(session.id)?` が `Some(observed)` かつ `photo.captured_at_utc > observed` のとき `Ok(LinkOutcome::Deferred)` を返す。XMP フォールバックや推定リンクへ進まない。
- 通常の紐付け成功は `Linked`、該当なしは `NotLinked`。
- `relink_unlinked` は `Deferred` を飛ばし、`NotLinked` のみ `record_link_attempt` を呼ぶ。
- 既存テスト `player_renames_on_leave_and_rejoin_reach_photo_players` は撮影時刻が最後の取り込み行を超えないよう、撮影時刻以降のタイムスタンプ付きログ行を追加して維持する。

- [x] **Step 4: テストを実行して通過を確認する**

Run: `cargo test -p vrc-photon-core linker`
Expected: PASS。

- [x] **Step 5: コミット**

```bash
git add crates/core/src/linker.rs
git commit -m "fix(core): defer photos outside an open session's log range"
```

---

### Task 4: デーモンの未読ゲートと延期結果の扱い

**Files:**
- Modify: `crates/daemon/src/logs.rs`
- Modify: `crates/daemon/src/scan.rs`
- Test: `crates/daemon/src/tests.rs`

**Interfaces:**
- Consumes: `LinkOutcome`, `link_photo_with_xmp_outcome`（Task 3）
- Produces: `Daemon::latest_log_is_caught_up(&mut self) -> Result<bool>`
  - ログ未設定 / ログファイルなし → `true`
  - 最新ログの現在サイズ取得に失敗 → `false`（延期）
  - `db.log_offset(path)?.unwrap_or(0) == size` のときだけ `true`
- Produces: `Daemon::link_unlinked` 冒頭で未読時は `Ok(())` で戻る。
- Produces: `relink_photos_outside_lock` は `Deferred` で `record_link_attempt` を呼ばない。

- [x] **Step 1: 失敗するデーモンテストを書く**

`crates/daemon/src/tests.rs` に、未読がある間は紐付けされないことを確かめるテストを追加する。

```rust
#[test]
fn unread_log_blocks_photo_linking_until_ingestion_catches_up() {
    let dir = tempfile::tempdir().unwrap();
    let mut daemon = test_daemon(&dir);
    let photo_dir = dir.path().join("photos");
    write_photo(&photo_dir.join("VRChat_2026-10-21_21-24-00.000_4x3.png"));
    let log_path = dir.path().join("logs/output_log_2026-10-21_21-00-00.txt");
    let join = "2026.10.21 21:23:12 Debug      -  [Behaviour] Joining wrld_test:12345~region(jp)";
    let after_photo = "2026.10.21 21:24:30 Debug      -  [Behaviour] unrelated event";
    std::fs::write(&log_path, format!("{join}\n{after_photo}\n")).unwrap();

    // 未読がある間に scan 由来の link_unlinked が走っても紐付けない。
    daemon.scan_photos().unwrap();
    {
        let db = daemon.db.lock().unwrap();
        let photo = db.photo_by_path(photo_dir.join("VRChat_2026-10-21_21-24-00.000_4x3.png").to_str().unwrap()).unwrap().unwrap();
        assert!(db.photo_context(photo.id).unwrap().is_none());
    }

    daemon.ingest_logs().unwrap();
    let db = daemon.db.lock().unwrap();
    let photo = db.photo_by_path(photo_dir.join("VRChat_2026-10-21_21-24-00.000_4x3.png").to_str().unwrap()).unwrap().unwrap();
    assert!(db.photo_context(photo.id).unwrap().is_some());
}
```

さらに、末尾が不完全な行の状態で `latest_log_is_caught_up()` が `false` になり、改行追加後の取り込みで `true` になるテストを追加する。ログ切り詰め（offset > size）で `false` になるテストも追加する。

- [x] **Step 2: テストを実行して失敗を確認する**

Run: `cargo test -p vrc-photon-daemon unread_log_blocks_photo_linking_until_ingestion_catches_up`
Expected: 未読ゲート未実装のため、scan 時点で紐付いて FAIL。

- [x] **Step 3: 実装する**

`logs.rs`:
- `Daemon::latest_log_is_caught_up(&mut self) -> Result<bool>` を追加。`log_locator` の初期化・更新は `ingest_logs` と同じ規則にし、最新ログの `metadata.len()` と `db.log_offset(path_string)?.unwrap_or(0)` を比較する。`log_dir` が未設定またはディレクトリでない場合は `true`、最新ログが `None` の場合は `true`。
- `ingest_logs` のロガー初期化と重複するなら既存挙動（エラー報告）を壊さない範囲で共通化する。

`scan.rs`:
- `link_unlinked` の先頭で `if !self.latest_log_is_caught_up()? { return Ok(()); }`。
- `relink_photos_outside_lock` を `link_photo_with_xmp_outcome` に切り替え、`Linked` はカウント、`NotLinked` のみ `record_link_attempt`、`Deferred` は何も記録しない。

- [x] **Step 4: テストを実行して通過を確認する**

Run: `cargo test -p vrc-photon-daemon unread_log_blocks_photo_linking_until_ingestion_catches_up`
Expected: PASS。

- [x] **Step 5: コミット**

```bash
git add crates/daemon/src/logs.rs crates/daemon/src/scan.rs crates/daemon/src/tests.rs
git commit -m "fix(daemon): skip linking while logs are unread"
```

---

### Task 5: 上限超過ログの複数インスタンス取り込みテストと既存テスト調整

**Files:**
- Modify: `crates/daemon/src/tests.rs`
- Modify: 必要に応じて `crates/core/src/linker.rs` の既存テストフィクスチャ

**Interfaces:**
- Consumes: Task 1〜4 の実装とテスト APIs。

- [x] **Step 1: 上限超過ログの統合テストを追加する**

`crates/daemon/src/tests.rs` に追加する。

- 行数上限テスト:
  - 写真 2 枚（例: `VRChat_2026-10-21_21-24-00.000_4x3.png` と `21-26-00`）を写真フォルダに置く。
  - 最新ログは 5000 行を超える。先頭にワールド A の join/name、5000 行目付近まで filler、その後にワールド B の join/name と退出行を置く。写真 A は A の、写真 B は B の撮影時刻にする。
  - `run_once()` 後（1パス目で未読が残る状態）は両写真とも `photo_context` が無く、`link_attempts == 0` であることを確認。
  - `ingest_logs()` を未読が解消するまで繰り返し、各写真の `photo_context.session_id` が `session_at(captured_at)` と一致し、`instance_id` が撮影時点のインスタンス（A/B で異なる値）であることを確認。
- バイト上限テスト:
  - `LOG_READ_MAX_BYTES` を超えるが各行は上限未満のログ（改行付きで複数行）に複数インスタンスの移動を含め、同様に追いつき後に正しく紐付くことを確認する。
- 末尾不完全行・切り詰めのテストは Task 4 で追加したものを拡充する。

- [x] **Step 2: 新しい統合テストを実行する**

Run: `cargo test -p vrc-photon-daemon unread`
Expected: 追加した統合テストが PASS。

- [x] **Step 3: 既存テストの前提を更新する**

`cargo test --workspace` を実行し、終了時刻未確定セッションの範囲外時刻へ即座に紐付く前提の既存テスト（例: `end_to_end_scan_log_and_link`、`rescan_command_retries_a_photo_in_link_backoff`、`relog_command_retries_a_photo_in_link_backoff`）を、撮影時刻以降のログ行またはセッション終了行をフィクスチャに追加する形で更新する。弱めるのではなく、「範囲外なら延期、範囲内なら紐付け」を検証する形にする。

- [x] **Step 4: workspace のテストを実行する**

Run: `cargo test --workspace`
Expected: 全テスト PASS。

- [x] **Step 5: フォーマット・clippy・全テストを実行する**

Run: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: すべて PASS。

- [x] **Step 6: コミット**

```bash
git add crates/daemon/src/tests.rs crates/core/src/linker.rs
git commit -m "test: cover unread log reconciliation across instances"
```

---

## 完了条件

- migration v2 と `observed_until` が実装され、NULL の旧データ互換がテストされている。
- 未読ログがある間、scan / ingest / コマンド経由の紐付けがすべて延期される。
- 行数・バイト上限を超える未読ログでも、追いつき後に各写真が撮影時点のセッション・インスタンスへ紐付く。
- `Deferred` がリトライ回数・バックオフを消費せず、XMP のみのリンクも書かない。
- `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` が PASS。
