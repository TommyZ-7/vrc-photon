# データモデル

## 1. 保存先

- DB: ユーザーデータディレクトリ配下 `vrc-photon/library.db`
  - Linux: `~/.local/share/vrc-photon/library.db`
  - Windows: `%LOCALAPPDATA%\vrc-photon\library.db`
- サムネイル: 同ディレクトリの `thumbnails/<photo_id>-s<幅>x<高さ>.bc7`。隣に元ファイルの `mtime + size`、平均色、回転状態を記録した `.bc7.meta` を置く。旧形式のファイルはサムネイルキャッシュとして扱わない。
- AI プラグイン: 同ディレクトリの `plugins/<plugin_id>/<variant>/<version>/`
- AI モデル: 同ディレクトリの `plugins/<plugin_id>/models/<revision>/`
- タグ付け用スナップショット: 同ディレクトリの `cache/tagging/<job_id>.jpg`（一時ファイル）
- アプリログ: 同ディレクトリの `logs/`
  - UI: `logs/vrc-photon.log`
  - デーモン: `logs/vrc-photon-daemon.log`
  - 起動時に10 MiB以上なら `logs/<name>.log.1` へローテーションする（例: `vrc-photon.log.1`）。
- 写真ファイルとVRChatログはアプリ管理外。DBにはパスと解析結果だけを保存する。

`VRC_PHOTON_DB` でDBパスを上書きできる。

## 2. SQLite設定

`Db::open` で以下を設定する。

```sql
PRAGMA foreign_keys = ON;
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA busy_timeout = 5000;
```

- `user_version` でスキーマバージョンを管理する。
- 現在のバージョンは **2**。このビルドが理解できる最大値（2）でもあり、
  `user_version` が 3 以上の DB は `Db::open` / `Db::open_read_only` の
  どちらでも型付きエラーで拒否する（古いアプリで新スキーマを書き換えない）。
- 新規 DB は `SCHEMA_V1` を 1 トランザクションで実行し、同じトランザクションで
  migration を現行版まで適用する。`user_version = 2` と `schema_migrations` の
  v1/v2 行を作る。
- 1.0.0 未満の DB は存在しない前提で、0.x からの移行は行わない。旧 0.x の
  `user_version`（18/20/21 など）は v1 より大きいため「新しすぎる DB」として
  拒否される。
- 詳細は [`docs/database-initialization.md`](database-initialization.md) を参照。

## 3. テーブル

### `library_roots`

写真ルート。VRChatフォルダと取り込み先を区別する。

| 列 | 型 | 説明 |
|---|---|---|
| id | INTEGER PK | |
| path | TEXT UNIQUE | ルートの絶対パス |
| kind | TEXT | `reference` / `managed` |
| created_at | TEXT | |

### `photos`

写真1枚。`abs_path` を元ファイルの同一性キーにしつつ、移動時は同じ `id` のパスを書き換える。

| 列 | 型 | 説明 |
|---|---|---|
| id | INTEGER PK | |
| root_id | INTEGER FK | `library_roots.id` |
| rel_path | TEXT | ルートからの相対パス（`/` 区切り） |
| abs_path | TEXT UNIQUE | 絶対パス |
| file_name | TEXT | ファイル名 |
| captured_at_utc | INTEGER | 撮影時刻（UTC epoch秒） |
| captured_at_local | TEXT | 撮影時刻（ローカル壁時計、ミリ秒付き） |
| tz_offset_sec | INTEGER | 撮影時のUTCオフセット |
| width / height | INTEGER | ピクセル寸法 |
| file_size | INTEGER | バイト |
| mtime | INTEGER | ファイル更新時刻（epoch秒） |
| blake3 | TEXT | 元画像のBLAKE3。移動・改名・重複判定に使う。未計算はNULL |
| status | TEXT | `present` / `replaced` / `missing` / `deleting`。未知の値は読み込み時に `unknown` として扱う |
| is_favorite | INTEGER | 0/1 |
| note | TEXT | メモ |
| display_derivative_id | INTEGER FK | `replaced` のとき表示に使う `derivatives.id` |
| link_attempts | INTEGER | リンク失敗回数。成功で0に戻る（V15） |
| link_next_retry_at | INTEGER | 次回リンク再試行時刻（UTC epoch秒、NULLは即時）（V15） |
| created_at / updated_at | TEXT | RFC3339 |

制約:

- `UNIQUE(abs_path)`
- `UNIQUE(root_id, rel_path)`

インデックス:

```sql
idx_photos_captured(captured_at_utc DESC)
idx_photos_captured_id(captured_at_utc DESC, id DESC) WHERE status IN ('present', 'replaced')
idx_photos_favorite(is_favorite) WHERE is_favorite = 1
idx_photos_blake3(blake3)
idx_photos_move_match(status, file_size, captured_at_utc)
```

`deleting` は手動削除の要求済みで、デーモンの実行待ち。`status IN ('present', 'replaced')` の可視クエリから外れ、行とメタデータは削除完了後も `missing` として残る。

未知の status は `present` に丸めず `unknown` として読む。可視クエリにも含めない。
スキャン再取り込み（`upsert_photo`）と移動時の rebind は、既存の未知 status を
`present` へ書き換えずそのまま保持する。

### `worlds`

| 列 | 型 | 説明 |
|---|---|---|
| id | INTEGER PK | |
| world_id | TEXT UNIQUE | `wrld_...` |
| name | TEXT | 表示名。ログ/XMP、または任意の VRChat API 解決から取得 |
| name_source | TEXT | `log` / `xmp` / `vrchat-api` など |
| alias | TEXT | 手動エイリアス用（現状UI未接続） |
| first_seen / last_seen | TEXT | |

`name` が NULL のときだけ API 名を `name_source='vrchat-api'` で保存する。
ログ/XMP名が既にある場合は上書きしない。逆に API 名が先に入った場合は、
後から届いたログ/XMP名で上書きできる。表示は常に `alias` → `name` の順。

### `world_name_lookups`

VRChat API によるワールド名解決の耐久キュー。デーモンの `world-name`
ワーカーだけが処理する。1ワールドにつき最大1行。

| 列 | 型 | 説明 |
|---|---|---|
| world_db_id | INTEGER PK/FK | `worlds.id`。`ON DELETE CASCADE` |
| status | TEXT | `pending` / `retry` / `resolved` / `not_found` / `failed` |
| attempts | INTEGER | 失敗の回数（429 では増やさない） |
| next_attempt_at | INTEGER | 次回試行時刻（epoch秒）。`NULL` は即時または terminal |
| last_attempt_at | INTEGER | 最後に試行した時刻（epoch秒） |
| last_error | TEXT | `network` / `http_429` / `http_5xx` / `not_found` / `invalid_response` / `http_4xx` などの固定コード。レスポンス本文は保存しない |
| updated_at | TEXT | RFC3339 |

`status` の意味:

| status | 意味 | 再試行 |
|---|---|---|
| `pending` | 未試行。`next_attempt_at` は NULL | 即時 |
| `retry` | 一時失敗（429 / 5xx / ネットワーク） | `next_attempt_at` 以降 |
| `resolved` | 名前を保存済み、またはログ/XMP名で解決済み | なし |
| `not_found` | 404 | 24時間後 |
| `failed` | 3xx（リダイレクト）、その他の4xx、`invalid_world_id` / `response_too_large` / 不正レスポンスなど | なし（terminal） |

インデックス:

```sql
idx_world_name_lookups_due(status, next_attempt_at)
```

- `pending` / `retry` / `not_found` かつ `next_attempt_at` が到来した行を、
  `COALESCE(next_attempt_at, 0), world_db_id` 順で1件取得する。
- 名前を保存したとき、同じワールドに紐づく `photo_context.world_name` の
  `NULL` を埋め、更新があれば `library_revision` を進める。
- ログ/XMP名が先に保存された行は `resolved` になり、API を呼ばない。

### `sessions`

VRChatの1滞在。

| 列 | 型 | 説明 |
|---|---|---|
| id | INTEGER PK | |
| log_file | TEXT | ログファイルパス |
| started_at | INTEGER | ワールド参加時刻（UTC epoch秒） |
| ended_at | INTEGER | 退出時刻。NULLは継続中 |
| world_id | INTEGER FK | `worlds.id` |
| instance_id | TEXT | `12345~region(jp)` など |
| observed_until | INTEGER | 取り込み済みの最新ログ時刻（UTC epoch秒）。終了時刻未確定セッションの紐付け上限。NULLは旧データ互換で上限なし（V2） |

インデックス:

```sql
idx_sessions_started(started_at)
idx_sessions_ended(ended_at) WHERE ended_at IS NOT NULL
```

`sessions_near` は撮影時刻の前後に開始/終了したセッションを、この2つの
範囲インデックスを使う `UNION` で引く。同じセッションが両方に一致しても
`UNION` で1行に畳まれ、`started_at` 順に最大2件を返す。

### `session_players`

セッション内のプレイヤー入退室。

| 列 | 型 | 説明 |
|---|---|---|
| id | INTEGER PK | |
| session_id | INTEGER FK | `sessions.id` |
| user_id | TEXT | `usr_...`。取れない古いログは `name:<表示名>` |
| display_name | TEXT | |
| joined_at | INTEGER | |
| left_at | INTEGER | NULLは在室中 |

制約: `UNIQUE(session_id, user_id)`

### `photo_context`

写真と撮影時の文脈。写真1枚につき最大1行。

| 列 | 型 | 説明 |
|---|---|---|
| photo_id | INTEGER PK/FK | `photos.id` |
| session_id | INTEGER FK | 紐付いたセッション。XMPのみならNULL |
| world_id | INTEGER FK | |
| world_name | TEXT | ログ/XMP/API の表示名。リンク時点で NULL なら、名前が解決したときにバックフィルされる |
| instance_id | TEXT | |
| link_method | TEXT | `log` / `log+xmp` / `xmp` / `log-estimated` / `demo` |
| confidence | REAL | 1.0（log+xmp）、0.9（log）、0.6（log-estimated）、0.4（xmp） |
| author | TEXT | XMPの撮影者（v2で追加） |
| linked_at | TEXT | |

### `photo_players`

写真撮影時に在室していたプレイヤー。

| 列 | 型 | 説明 |
|---|---|---|
| photo_id | INTEGER FK | |
| user_id | TEXT | |
| display_name | TEXT | |

主キー: `(photo_id, user_id)`

### `tags` / `photo_tags`

| テーブル | 列 |
|---|---|
| `tags` | `id`, `name UNIQUE` |
| `photo_tags` | `photo_id`, `tag_id`（主キー両方） |

AI タグはこの2テーブルを使わず、下記の `photo_ai` / `photo_ai_tags` に分離する。

### `plugin_installations`

AI プラグインのインストール単位。`(plugin_id, variant, version)` で複数の
variant / version を共存させる。active は plugin ごとに1行だけ。

| 列 | 型 | 説明 |
|---|---|---|
| plugin_id | TEXT | `vrc-photon-autotag` など |
| variant | TEXT | `<platform>-<backend>`（例: `linux-vulkan`） |
| version | TEXT | プラグインの semver |
| protocol_version | INTEGER | sidecar 通信規約のメジャー |
| path | TEXT | 展開先ディレクトリ |
| manifest_json | TEXT | 署名検証済み manifest の生 JSON |
| catalog_version | TEXT | 同期したカタログ版 |
| active | INTEGER | 0/1 |
| installed_at / updated_at | TEXT | RFC3339 |

制約・インデックス:

```sql
PRIMARY KEY (plugin_id, variant, version);
CREATE UNIQUE INDEX idx_plugin_installations_one_active
    ON plugin_installations(plugin_id) WHERE active = 1;
```

### `plugin_state`

プラグインごとのモデル状態・進捗・probe 結果。モデルは variant ではなく
`plugin_id` 単位で共有する。

| 列 | 型 | 説明 |
|---|---|---|
| plugin_id | TEXT PK | |
| model_state | TEXT | `missing` / `downloading` / `verifying` / `ready` / `error` |
| model_revision | TEXT | manifest の `model.revision` |
| model_bytes_downloaded | INTEGER | ファイル横断の累計バイト |
| model_bytes_total | INTEGER | 合計サイズ。不明なら NULL |
| model_error | TEXT | 失敗理由（`interrupted` など） |
| probe_json | TEXT | `--probe` の JSON をそのまま保存 |
| updated_at | TEXT | RFC3339 |

`probe_json` は設定画面のバックエンド表示、`tagging_ready` の判定、
再起動後の状態復元に使う。ファイルの存在とサイズだけでは probe の成否を
判断できないため、この列を使う。

### `ai_tag_definitions`

sidecar の hello が返すカタログを同期したもの。`tag_key` は不変で、
表示名・説明・既定閾値はカタログ更新で変わる。

| 列 | 型 | 説明 |
|---|---|---|
| plugin_id | TEXT | |
| tag_key | TEXT | タグの安定キー（例: `sea`） |
| branch | TEXT | `indoor` / `outdoor` |
| name | TEXT | 日本語表示名。プロンプトにも使う |
| name_en | TEXT | 英語表示名。NULL 可 |
| description | TEXT | タグの説明 |
| default_threshold | REAL | 既定閾値 |
| sort_order | INTEGER | 表示順 |
| catalog_version | TEXT | 同期元のカタログ版 |
| updated_at | TEXT | RFC3339 |

主キー: `(plugin_id, tag_key)`

### `ai_tag_thresholds`

利用者によるタグ別閾値の上書き。行がなければ
`ai_tag_definitions.default_threshold` を使う。

| 列 | 型 | 説明 |
|---|---|---|
| plugin_id | TEXT | |
| tag_key | TEXT | |
| threshold | REAL | 0.0〜1.0 |
| updated_at | TEXT | RFC3339 |

主キー: `(plugin_id, tag_key)`。閾値を変更すると、再推論せずに
`photo_ai_tags.applied` を再計算する。

### `photo_ai`

写真1枚につき最大1行の AI 判定結果。

| 列 | 型 | 説明 |
|---|---|---|
| photo_id | INTEGER PK/FK | `photos.id`。`ON DELETE CASCADE` |
| plugin_id | TEXT | |
| variant | TEXT | 実行時の active variant |
| sidecar_version | TEXT | hello の `sidecar_version` |
| model_version | TEXT | `model.id` + `model.quantization` |
| model_revision | TEXT | hello の `model.revision` |
| catalog_version | TEXT | hello の `catalog.version` |
| source | TEXT | `original` / `derivative` |
| presence_threshold | REAL | 判定時の存在閾値 |
| character_present | INTEGER | 0/1 |
| presence_probability | REAL | P(yes) |
| people_min / people_max | INTEGER | 人数区間。present=false なら 0 |
| people_median | INTEGER | 人数の中央値 |
| place_branch | TEXT | `indoor` / `outdoor` / `other` |
| place_probabilities_json | TEXT | 3分岐の確率 JSON |
| tagged_at | TEXT | RFC3339 |

### `photo_ai_tags`

判定した分岐のタグ別確率。屋内なら屋内タグ、屋外 / その他なら屋外タグを
持つ。

| 列 | 型 | 説明 |
|---|---|---|
| photo_id | INTEGER FK | `photos.id`。`ON DELETE CASCADE` |
| plugin_id | TEXT | |
| tag_key | TEXT | |
| probability | REAL | P(yes) |
| applied | INTEGER | 実効閾値以上なら 1 |
| model_version | TEXT | |
| catalog_version | TEXT | |
| tagged_at | TEXT | RFC3339 |

主キー: `(photo_id, plugin_id, tag_key)`

- `applied` は `probability >= COALESCE(ai_tag_thresholds.threshold,
  ai_tag_definitions.default_threshold)`。
- 再タグ付けで写真の分岐が変わることがあるため、結果の書き込み時は
  既存の `photo_ai_tags` を `DELETE` してから、その回の判定タグだけを
  INSERT する。前回の分岐のタグを残さない。
- 手動タグ（`tags` / `photo_tags`）とは SQL レベルで分離し、AI タグの
  読み書きが手動タグに触れないようにする。

インデックス:

```sql
idx_photo_ai_tags_applied(plugin_id, tag_key, applied, photo_id);
idx_photo_ai_people(people_min, people_max);
```

### `tagging_jobs`

AI タグ付けの耐久キュー。デーモン再起動後も `pending` を再開できる。

| 列 | 型 | 説明 |
|---|---|---|
| id | TEXT PK | UUID |
| photo_id | INTEGER FK | `photos.id`。`ON DELETE CASCADE` |
| plugin_id | TEXT | |
| variant | TEXT | claim 時に確定。未 claim は NULL |
| status | TEXT | `waiting` / `pending` / `processing` / `completed` / `failed` / `cancelled` |
| progress | REAL | 0.0〜1.0 |
| stage | TEXT | `presence` / `people_count` / `place_class` / `place_tags` / `write` |
| error | TEXT | `TaggingErrorCode`（`plugin_not_ready`、`sidecar_exited` など） |
| retry_count | INTEGER | 自動再試行の回数。既定0、上限2 |
| created_at / started_at / finished_at | TEXT | RFC3339 |

`status` の意味:

| status | 意味 | claim 対象 |
|---|---|---|
| `waiting` | バックログ専用。利用者が「待機中のものを処理」するか、その写真を手動でタグ付けするまで実行しない | いいえ |
| `pending` | 実行可能。ワーカーが取得する | はい |
| `processing` | 実行中 | いいえ |
| `completed` | 正常終了 | いいえ |
| `failed` | 自動再試行の上限到達、または非 retryable エラー | いいえ |
| `cancelled` | 利用者キャンセル、写真消失、強制削除 | いいえ |

- 新規写真の自動投入と手動実行は `pending` で積む。バックログは `waiting` で
  積み、一括解放操作か、対象写真の手動タグ付けで `pending` へ移す。
- active なジョブ（`waiting` / `pending` / `processing`）は partial unique
  index により写真・プラグイン単位で重複しない。
- デーモン起動時に `processing` が残っていれば `pending` に戻す。
  `retry_count` は増やさない。
- 削除要求は active なタグ付けジョブをブロッカーとして扱う。失敗ジョブは
  `force=0` の削除をブロックする。強制削除は対象写真のタグ付けジョブを
  `cancelled` にし、sidecar の遅延結果を書き込まない。

インデックス:

```sql
idx_tagging_jobs_status(status);
idx_tagging_jobs_claim(status, created_at);
idx_tagging_jobs_photo(photo_id, created_at);
idx_tagging_jobs_plugin_status(plugin_id, status);
idx_tagging_jobs_active_list(created_at DESC, id DESC)
    WHERE status IN ('waiting', 'pending', 'processing');
CREATE UNIQUE INDEX idx_tagging_jobs_active
    ON tagging_jobs(photo_id, plugin_id)
    WHERE status IN ('waiting', 'pending', 'processing');
```

### `compression_profiles`

プロファイル本体はJSONで保存し、検索用に一部を列に持つ。

| 列 | 型 | 説明 |
|---|---|---|
| id | TEXT PK | UUID |
| name | TEXT | |
| json | TEXT | `CompressionProfile` のJSON |
| sort_order | INTEGER | 並び順（0始まり） |

`sort_order` は挿入時に末尾へ割り当て、編集では変わらない。並び替え・複製時に全行を `0..n-1` へ正規化する。削除後の欠番は許容する。

プロファイルは手動圧縮専用で、自動圧縮・クリップボード・Discord の設定は
`AppSettings` 側に持つ。役割フラグ `auto_enabled` / `clipboard` / `discord` は
モデル・JSON・DB から廃止した。新規 DB では次の3件をシードする。

| 名前 | 形式 | 備考 |
|---|---|---|
| `無劣化webp` | WebP ロスレス | 出力 `compressed/` |
| `discord用webp` | WebP ロスレス | 2560×1440、`discord/`、`_discord` |
| `高画質webp` | WebP Q90 | 出力 `webp/` |

### `derivatives`

圧縮生成物。元写真1枚に複数。

| 列 | 型 | 説明 |
|---|---|---|
| id | INTEGER PK | |
| photo_id | INTEGER FK | |
| path | TEXT UNIQUE | 生成ファイルパス |
| format | TEXT | `jpeg` / `webp` / `avif` / `jxl` |
| width / height | INTEGER | |
| file_size | INTEGER | |
| profile_id | TEXT | 手動圧縮のプロファイル。自動圧縮は `NULL` |
| origin | TEXT | `auto` / `manual` |
| policy | TEXT | `keep` / `replace`（手動は常に `keep`） |
| created_at | TEXT | |

### `compression_jobs`

永続キュー。デーモン再起動後も `pending` を再開できる。キューは自動圧縮と手動圧縮で共有し、UIはダッシュボードに表示する。

| 列 | 型 | 説明 |
|---|---|---|
| id | TEXT PK | UUID |
| photo_id | INTEGER FK | |
| profile_id | TEXT | 手動圧縮のプロファイル。自動圧縮は `NULL` |
| origin | TEXT | `auto` / `manual` |
| status | TEXT | `waiting` / `pending` / `processing` / `completed` / `failed` / `cancelled`。未知の値は読み込み時に `unknown` として扱う |
| progress | REAL | 0.0〜1.0 |
| error | TEXT | |
| output_path | TEXT | |
| policy | TEXT | `keep` / `replace` |
| output_dir | TEXT | 手動圧縮の出力先上書き。`NULL` はプロファイルの `output_dir` を使う |
| retry_count | INTEGER | ユーザーが実行済みの再試行回数。既定0、上限3 |
| created_at / started_at / finished_at | TEXT | |

インデックス:

```sql
idx_jobs_claim(status, created_at)
idx_jobs_created(created_at DESC)
idx_jobs_auto_once(photo_id) WHERE origin = 'auto'
```

`idx_jobs_claim` は `pending` の取得（`status` 等値 + `created_at` 順）、
`idx_jobs_created` は新しい順の一覧に使う。`idx_jobs_auto_once` は1写真につき
自動圧縮ジョブを1件に制限する。`idx_jobs_status` と `idx_jobs_photo_profile` も残す。

未知の status は `pending` に丸めない。取得対象にも含めず、削除警告では
`unknown` 件数として未完了扱いに数える。

`retry_count` は自動リトライの回数ではない。再試行は `status='failed'` かつ `retry_count < 3` の行だけを対象に、進捗・エラー・開始/終了時刻をリセットし、`retry_count` を1増やして `pending` に戻す。上限到達後は更新しない。写真・プロファイル（手動の場合）・方針は変えない。

`waiting` は自動圧縮の即時実行がOFFのときに積まれる未実行状態。ワーカーは取得しない。ダッシュボードの「待機をすべて圧縮」が、自動圧縮の `waiting` を `pending` に一括変更する。手動圧縮のジョブは `output_dir` でプロファイルの出力先を上書きでき、デーモンはこの値をプロファイルより優先する。クリップボード出力はジョブを作らない。

取得は単一SQLで原子的に行う。

```sql
UPDATE compression_jobs
SET status = 'processing', started_at = ?1
WHERE id = (
  SELECT id FROM compression_jobs
  WHERE status = 'pending'
  ORDER BY created_at LIMIT 1
)
RETURNING ...;
```

### `send_outbox`

Discord 送信の耐久キュー。UI と自動検出は enqueue だけを行い、デーモンの
`discord-send` ワーカーが送信する。テスト送信も同じ経路を通る。

| 列 | 型 | 説明 |
|---|---|---|
| id | INTEGER PK AUTOINCREMENT | |
| photo_id | INTEGER FK | `photos.id`。テスト送信だけ `NULL` |
| kind | TEXT NOT NULL | `photo` / `test` |
| origin | TEXT NOT NULL | `manual` / `auto` |
| status | TEXT NOT NULL | `waiting` / `pending` / `processing` / `sent` / `failed` / `cancelled`。未知の値は読み込み時に `unknown` として扱う |
| source | TEXT | 送信時に確定する `original` / `profile` / `derivative` |
| profile_id | TEXT | 実際に使った `compression_profiles.id`。原画送信と表示用派生の送信では `NULL` |
| destination | TEXT | 送信時点の送信先名のスナップショット |
| attempts | INTEGER NOT NULL DEFAULT 0 | 再試行可能な失敗（5xx／ネットワーク）の回数。429 と terminal の 4xx では増やさない |
| next_attempt_at | INTEGER | 次回試行時刻（epoch 秒）。`NULL` は即時 |
| discord_message_id | TEXT | `wait=true` の応答から取得 |
| discord_channel_id | TEXT | 同上 |
| discord_guild_id | TEXT | 同上 |
| error_code | TEXT | UI が翻訳する安定 ID（`http_401`、`too_large`、`interrupted` など） |
| error_detail | TEXT | サニタイズ済みの短文（最大 200 文字）。URL・トークンを含めない |
| created_at | TEXT NOT NULL | RFC3339 |
| started_at | TEXT | RFC3339。未取得は `NULL` |
| finished_at | TEXT | RFC3339。terminal 以外は `NULL` |

制約・インデックス:

```sql
CREATE UNIQUE INDEX idx_send_outbox_active_photo
    ON send_outbox(photo_id)
    WHERE photo_id IS NOT NULL
      AND status IN ('waiting', 'pending', 'processing');

CREATE INDEX idx_send_outbox_due
    ON send_outbox(status, next_attempt_at, id);

CREATE INDEX idx_send_outbox_photo
    ON send_outbox(photo_id);
```

- 部分 UNIQUE インデックスにより、1 写真につきアクティブな送信は 1 件だけ。
  `sent` / `failed` / `cancelled` の後は再送できる。テスト送信は `photo_id` が
  `NULL` のためこの制約を受けない。未知の `status` は新しい版が書いた値として
  `unknown` で読み、terminal として扱わない。
- 取得は `pending` かつ `next_attempt_at` が到来した行を 1 件、単一 UPDATE で
  `processing` にする。`waiting` は取得しない。`waiting` は自動送信の待機
  モード専用で、一括解放操作か、同じ写真の手動送信で `pending` に移す。
- `attempts` は 5xx／ネットワークの失敗で増える。429 は `retry_after` 後に
  再送し、`attempts` を据え置く。`error_code` は `network`、`rate_limited`、
  `http_400` / `http_401` / `http_403` / `http_404` / `http_413`、`http_5xx`、
  `too_large`、`photo_missing`、`profile_missing`、`encode_failed`、
  `interrupted`、`webhook_invalid`、`unknown`。
- `error_detail` は失敗理由の短文（最大 200 文字）。HTTP エラーでは Discord の
  `message` を切り詰めたものを使う。生のレスポンス本文、Webhook URL、トークンは
  保存しない。
- ワーカー起動時に `processing` が残っていれば、自動再送せず
  `failed`（`error_code='interrupted'`）にする。Discord に冪等キーがないため。
- terminal 行（`sent` / `failed` / `cancelled`）は最新 500 件を上限として、
  送信完了後に古い行を削除する。UI に送信履歴は表示せず、「履歴を消去」も
  置かない。terminal 行は通知とテスト送信の結果解決のために保持する。
- 待機行の削除は `DELETE ... WHERE status='waiting'` で行そのものを消す。
  `sent` / `failed` / `cancelled` などの terminal 行は削除しない。
  `pending` / `processing` は削除できない。
- 削除要求と強制削除は、対象写真の `waiting` / `pending` / `failed` を
  `cancelled` にする。`processing` は完了まで残す。削除の実行はアクティブな
  送信がなくなるまで待つが、`failed` はブロックしない。
- 写真が `deleting` の間は新しい送信を enqueue しない。

### `deletion_requests`

写真の削除要求。デーモンが依存ジョブのドレイン後に実行する。写真1枚につき同時に1件だけ active（`pending` / `blocked` / `running`）になれる。

| 列 | 型 | 説明 |
|---|---|---|
| id | INTEGER PK | |
| photo_id | INTEGER FK | `photos.id` |
| reason | TEXT | `auto_replace` / `manual` |
| status | TEXT | `pending` / `blocked` / `running` / `completed` / `cancelled` |
| force | INTEGER | 1なら失敗ジョブを無視して実行 |
| blocked_reason | TEXT | `job_failed` / `file_error` / `missing_asset` |
| error | TEXT | ファイル移動などの失敗理由 |
| requested_at / started_at / finished_at | TEXT | RFC3339 |

制約・インデックス:

```sql
CREATE UNIQUE INDEX idx_deletion_requests_active
    ON deletion_requests(photo_id)
    WHERE status IN ('pending', 'blocked', 'running');
CREATE INDEX idx_deletion_requests_status
    ON deletion_requests(status, requested_at);
```

- `reason='manual'` は要求時に `photos.status='deleting'` にし、全派生ファイル→元画像→DB（`missing`）の順で実行する。
- `reason='auto_replace'` は `replace` 圧縮成功後に作られ、元画像だけを削除する。写真は `replaced` のまま一覧に残る。実行直前に表示用の圧縮版が実在するか再確認し、なければ元画像を残して `missing_asset` で保留する。
- `pending` はジョブの完了待ち。`blocked` は失敗ジョブ、ファイル移動エラー、圧縮版消失で停止中。`running` は実行中で、デーモン起動時に `started_at` を保持したまま `pending` へ戻す。
- 実行可能かの判定には、圧縮ジョブに加えて `send_outbox` のアクティブな行（`waiting` / `pending` / `processing`）を含める。要求時に `waiting` / `pending` / `failed` の送信はキャンセルし、`processing` は完了まで残す。
- 依存ジョブの失敗で `blocked` になった要求は、その写真の全ジョブが成功／取消になると `pending` に戻る。ファイル移動エラーと `missing_asset` はユーザーの再試行または強制削除まで `blocked` のままにする。
- 取消は `reason='manual'` かつ `started_at IS NULL` の要求だけに許可する。自動置換の取消は、残っている置換ジョブが要求を再作成するため提供しない。

### `daemon_errors`

デーモンの現在の処理エラー。操作ごとに最大1行。

| 列 | 型 | 説明 |
|---|---|---|
| operation | TEXT PK | `scan` / `log` / `link` |
| message | TEXT | UIに出す短文。書き込み時の言語で保存するフォールバック（例: 「ログフォルダが見つかりません: ...」） |
| detail | TEXT | パスやパーサエラーなどの詳細。NULL可 |
| occurred_at | TEXT | 最後に記録した日時（RFC3339） |
| attempts | INTEGER | 検出回数。同じ操作の失敗を記録するたびに1増える |
| message_key | TEXT | 翻訳カタログのキー（例: `daemon.log_dir_missing`）。NULL可 |
| message_args | TEXT | `message_key` に渡す引数のJSONオブジェクト。NULL可 |

- 同じ操作の新しい失敗は `message` / `detail` / `occurred_at` / `message_key` / `message_args` を置き換える。
- キーがある行はUIが現在の言語で描画し、キーがない技術メッセージは `message` をそのまま表示する。
- デーモンはメッセージと詳細の署名が変わったときだけ書き込むため、`attempts` はポーリング回数ではなく「異なる失敗を検出した回数」になる。
- 操作が成功すると行を削除する。`scan` は失敗のないフルスキャン、`log` は新しく処理できた行が1行以上あり、失敗もスキップもない取り込み、`link` は紐付け成功で消える。
- UIは発生時刻の降順、同時刻なら `operation` 順で読む。

### `daemon_commands`

UIからデーモンへの再実行要求。FIFOの小さなキュー。

| 列 | 型 | 説明 |
|---|---|---|
| id | INTEGER PK AUTOINCREMENT | 投入順 |
| command | TEXT | `rescan` / `relog` / `relink` |
| created_at | TEXT | 要求日時（RFC3339） |

- `request_daemon_command` は同じ `command` が未処理で残っていれば追加しない（重複排除）。
- デーモンは監視ループの先頭で全行を読み、同一トランザクションで削除する。未知の文字列は無視する。
- デーモン停止中もUIは要求を積める。起動後にまとめて処理される。
- 要求の処理前に設定を再読込し、写真フォルダの監視を張り直す。
- IPCの `wake_commands` はこのテーブルを変更しない。UIが積んだ行を見てデーモンのループを即時起床するだけ。IPCリクエスト側でコマンドを挿入しないため、二重実行にならない。
- 既存の3秒ポーリングとハートビートはIPCのフォールバックとして残る。

### `log_imports`

ログファイルごとの読み取り位置。

| 列 | 型 | 説明 |
|---|---|---|
| log_file | TEXT PK | |
| size | INTEGER | 読み取り時のサイズ |
| mtime | INTEGER | |
| last_offset | INTEGER | 次回読み取りバイト位置 |
| parser_version | TEXT | 現状 `1` |
| parsed_at | TEXT | |

### `schema_migrations`

適用済み schema 版の履歴。

| 列 | 型 | 説明 |
|---|---|---|
| version | INTEGER PK | 適用した schema 版 |
| applied_at | TEXT | 適用日時（RFC3339） |

- 新規 DB は v1 作成後に現行版まで移行し、各版を記録する。起動時の判定は `user_version` を正本とする。

### `app_settings`

| key | value |
|---|---|
| `app_settings` | `AppSettings` のJSON |
| `discord_webhook_url` | Discord Webhook URL（トークンを含む認証情報）。UI・ログにはマスクして出す |
| `daemon_heartbeat` | デーモンの最終ハートビート（epoch秒） |
| `daemon_supervisor` | 稼働中のデーモンの起動元。`systemd` または `app` |
| `library_revision` | 一覧変更の単調増加カウンタ。UIのページキャッシュ無効化に使う |
| `world_name_next_request_at` | ワールド名解決の次回リクエスト時刻（epoch秒）。再起動後も60秒間隔と 429 の待機を維持する |

`daemon_supervisor` はデーモン起動時に上書きされる。判定は `/proc/self/cgroup` の unit 名、または `INVOCATION_ID` と `SYSTEMD_EXEC_PID` が自プロセスを指すことを使う。UIはハートビートが新しい場合だけ値を表示し、停止中は「デーモン停止」を優先する。

`daemon_heartbeat` はUIの稼働判定に使う。UIはハートビートが20秒以内、またはIPC購読が接続中なら稼働中とみなす（長時間スキャン対策）。IPCが使えない場合は従来どおりハートビートだけに戻る。処理エラーの表示と再実行要求は `daemon_errors` / `daemon_commands` に分離し、`app_settings` には入れない。

`discord_webhook_url` は Discord 連携の Webhook URL を `AppSettings` の JSON とは
別のキーに保存する。読み書きは core の `load_discord_webhook` /
`save_discord_webhook` / `clear_discord_webhook` だけに閉じ込め、空文字は未設定と
みなす。URL を削除しても `discord_enabled` は残す。認証情報のため、DB バックアップ
にはこのキーが含まれる。

`AppSettings` の主なフィールド:

```text
photo_roots, log_dir, managed_dir, language,
import_preserve_folder_structure, import_include_root_folder,
autostart, tray, auto_compress_enabled, auto_compress,
auto_compress_queue_paused, auto_compress_keep_original,
auto_compression, clipboard_compression, discord_compression,
estimated_link, thumbnail_cache_mb, thumbnail_size,
compression_workers,
ui_sidebar_collapsed, ui_inspector_collapsed, ui_reduce_motion, ui_max_fps,
ui_ribbon_collapsed, ui_card_show_status, ui_card_show_world,
ui_card_show_date, ui_card_show_size, ui_card_size, ui_grid_gap,
ui_card_radius, ui_photos_view_mode, ui_theme_main, ui_theme_accent,
auto_update_check, update_last_checked_at,
world_name_resolution_enabled,
discord_enabled, discord_destination, discord_include_players,
discord_send_original, discord_auto, discord_queue_paused,
discord_consent_at,
ai_tagging_enabled, ai_tagging_auto, ai_tagging_queue_paused,
ai_presence_threshold, ai_tagging_backend, ai_tagging_idle_timeout_sec,
ai_model_license_consent_at, setup_completed
```

- `thumbnail_size` は 256 / 384 / 512 のいずれか（既定 256）。`thumbnail_cache_mb` は既定 8192、0 は無制限。
- `setup_completed` は初回セットアップの完了・閉じるで `true` になる。新規インストールの既定は `false`。1.0.0 の設定には必ず含まれ、欠損は parse error として扱う。
- `compression_workers` は 1〜4（既定 1）。
- `ui_grid_gap` は 0〜32（既定 14）、`ui_card_radius` は 0〜24（既定 13）。
- `ui_card_size` は `small` / `medium` / `large` / `extra_large`（既定 `medium`）。
- `ui_photos_view_mode` は `timeline` / `sessions`（既定 `timeline`）。
- `ui_max_fps` は 30 / 60 / 120 / 144 / 240 / 0（無制限、既定 60）。
- `import_preserve_folder_structure` / `import_include_root_folder` は既定 false。`include_root` は `preserve` が true のときだけ効果を持つ。
- `estimated_link` は既定 true、`auto_compress_enabled` は既定 false、`auto_compress_keep_original` は既定 true。
- `auto_compress` / `discord_auto` / `ai_tagging_auto` は `{ mode, scope, activated_at }` のオブジェクト。`auto_compress` は `Immediate / NewOnly`、`discord_auto` と `ai_tagging_auto` は `Off / NewOnly` を既定とする。
- `auto_compress_queue_paused` / `discord_queue_paused` / `ai_tagging_queue_paused` は既定 false。1.0.0 の設定には必ず含まれ、欠損は parse error として扱う。
- `auto_compression` は WebP ロスレス・リサイズなし、`discord_compression` は WebP ロスレス・2560×1440 の縮小のみ、`clipboard_compression` は 2560×1440 の縮小のみを既定とする。
- `thumbnail_cache_mb` / `compression_workers` / `estimated_link` は保存値のみで、設定画面には表示しない。

ワールド名解決の既定値:

- `world_name_resolution_enabled = false`

AI タグ付けの既定値:

- `ai_tagging_enabled = false`
- `ai_tagging_auto = { mode: Off, scope: NewOnly, activated_at: None }`
- `ai_tagging_queue_paused = false`
- `ai_presence_threshold = None`（sidecar の hello が返す既定値を使う。0.0〜1.0 に clamp）
- `ai_tagging_backend = "auto"`（`auto` / `vulkan` / `cuda` / `roc` / `cpu`。不明値は `auto`）
- `ai_tagging_idle_timeout_sec = 600`（30〜3600 に clamp）
- `ai_model_license_consent_at = None`（初回モデル DL 前の同意日時）

Discord 関連の既定値:

- `discord_enabled = false`
- `discord_destination = "Discord"`（空・空白のみは保存時に `"Discord"` へ戻す）
- `discord_include_players = false`
- `discord_send_original = true`
- `discord_auto = { mode: Off, scope: NewOnly, activated_at: None }`
- `discord_queue_paused = false`
- `discord_consent_at = None`（初回同意の記録）

### `queue_progress`

サイドバーの進行状況カードが使う、機能ごとの一連の仕事の進捗。

| 列 | 意味 |
|---|---|
| `feature` | `compression` / `discord` / `tagging` の主キー |
| `run_started_at` | 現在の一連の仕事の開始時刻。まだ一度も実行していないときは NULL（キューが空になっても最後の開始時刻を保持する） |
| `completed` | 現在の一連の仕事で成功した件数 |

- schema 初期化時に3機能の行を作る。
- `compression_jobs` / `send_outbox` / `tagging_jobs` の INSERT と status 更新に付けたトリガーが維持する。
  - アクティブ行（`waiting` / `pending` / `processing`）が1件もない状態でアクティブ行が入ると、`run_started_at` を現在時刻にし `completed` を0へ戻す。
  - 成功終了（`completed` / `sent`）へ遷移すると `completed` を1増やす。
  - 失敗・取消は増やさない。
- 行の削除や写真の CASCADE では `completed` を減らさない。履歴削除・UI再読み込み・再起動で完了数が失われないための独立カウンタ。

## 4. 不変条件

1. `photos.abs_path` は一意。移動はBLAKE3またはファイル名・サイズ・寸法・撮影時刻の一致で同じ `id` に再結合する。コピーは別写真として残す。
2. `photos.status='missing'` と `'deleting'` の写真はUI一覧に出さない。DBからは消さない。`replaced` は圧縮版を表示するため一覧に出す。
3. `photo_context` は写真ごとに1行。再紐付けはUPSERTで上書きする。
4. `derivatives.path` は一意。圧縮出力は既存ファイルを上書きしない。
5. `compression_jobs` は `pending` のものを1件ずつ原子的に取得する。`waiting` は取得せず、明示的な一括解放だけで `pending` に移す。`output_dir` が非NULLなら、プロファイルの `output_dir` より優先する。
6. 手動削除はDB削除ではなく、派生ファイル→元画像のOSゴミ箱移動→`status='missing'`。行とメタデータは残す。自動置換の削除要求は元画像だけを対象にし、写真は `replaced` のまま残す。
7. 生ログは保存しない。解析済みイベントのみ保存する。
8. `daemon_errors` は操作（`scan` / `log` / `link`）ごとに1行だけ。解消したら削除する。
9. `daemon_commands` は同名コマンドを重複して積まない。デーモンは取り出しと削除を同一トランザクションで行う。
10. `library_revision` はデーモン側の一覧変更（追加・移動・削除・置換・削除要求の取消）で単調増加し、UIのページキャッシュ無効化に使う。
11. IPCの `wake_commands` はDBを変更しない。UIが積んだ `daemon_commands` をデーモンが即時取り出すための通知で、IPC側からコマンドを挿入しない。
12. activeな `deletion_requests` がある写真には新しい圧縮ジョブを積まない。UIは要求をSQLiteに書き、`wake_jobs` でデーモンを起こすだけ。
13. `deletion_requests` は1写真につきactive 1件。実行列はデーモン起動時に `started_at` を保持したまま `pending` へ戻し、冪等なファイル手順で再開する。activeな要求がある写真は、スキャン時の再結合（rebind）でも新しいパスに付け替えない。
14. 強制削除（`force=1`）は `failed` を無視し、`waiting` / `pending` をキャンセルし、`processing` の完了を待つ。`processing` 中の入力ファイルを消さない。
15. `send_outbox` は1写真につき `waiting` / `pending` / `processing` のいずれか1件だけ。`sent` / `failed` / `cancelled` の後は再送できる。テスト送信は `photo_id=NULL` でこの制約を受けない。
16. `send_outbox.processing` はデーモン再起動時に `failed(interrupted)` へ移し、自動再送しない。送信結果が不明なメッセージを二重投稿しないため。
17. アクティブな送信がある写真は削除を開始しない。削除要求は `waiting` / `pending` / `failed` をキャンセルし、`processing` は完了まで残す。`failed` は削除をブロックしない。
18. `world_name_lookups` は1ワールドにつき1行。`resolved` / `failed` は再取得しない。`not_found` は24時間後にだけ再試行する。API 名は `worlds.name` が NULL のときだけ保存し、ログ/XMP/手動エイリアスを上書きしない。
19. AI タグ（`photo_ai` / `photo_ai_tags`）は手動タグ（`tags` / `photo_tags`）と独立する。AI の再計算・削除・アンインストールが手動タグを変更しない。
20. 同じ `plugin_id` の `plugin_installations.active = 1` は1行だけ。variant / version は共存でき、モデルは `plugin_id` 単位で共有する。
21. `tagging_jobs` の active（`waiting` / `pending` / `processing`）は写真・プラグイン単位で1件だけ。`waiting` はバックログ専用で、一括解放または対象写真の手動タグ付けだけが `pending` に移す。
22. active な `tagging_jobs` は削除をブロックする。`failed` のタグ付けジョブは `force=0` の削除をブロックし、強制削除は active なジョブをキャンセルしてから実行する。
23. プラグインのアンインストールで `delete_ai_tags=true` を選んだ場合だけ、`photo_ai` / `photo_ai_tags` / `ai_tag_definitions` / `ai_tag_thresholds` を削除する。既定は AI タグを残す。
24. キュー UI は3機能の `waiting` / `pending` / `processing` だけを表示する。`completed` / `sent` / `failed` / `cancelled` などの terminal 行は通知・テスト送信の結果解決のために DB に残すが、履歴 UI には表示しない。
25. 待機行の削除は行そのものを消し、部分ユニークインデックスを空けて同じ写真を再投入できるようにする。`pending` / `processing` は削除しない。
26. 機能別の一時停止は `auto_compress_queue_paused` / `discord_queue_paused` / `ai_tagging_queue_paused` に保存する。停止中はワーカーが新しいジョブを取得せず、実行中のジョブは完了する。自動投入は止めない。
27. `queue_progress` は機能ごとに現在の一連の仕事の開始時刻と成功件数を保持する。アクティブ行が空の状態からジョブが入ると開始し、成功終了で加算する。失敗・取消は加算せず、履歴削除や写真削除で完了数は減らない。
28. モデルの readiness 判定はファイルの存在とサイズだけを見る。SHA-256 はダウンロード / オフライン取込のときだけ検証する。

## 5. タイムゾーンと時刻

- VRChatのファイル名とログは**ローカル時刻**。
- `captured_at_local` に壁時計、`tz_offset_sec` にその時点のオフセットを保存する。
- 紐付けはローカル時刻ではなく `captured_at_utc` で行う。
- DSTの曖昧時刻は早期の解釈を採用する（`time::from_naive`）。

## 6. schema の初期化

新規 DB は `crates/core/src/db/schema.rs` の `SCHEMA_V1` を 1 回の
`IMMEDIATE` トランザクションで実行し、`user_version = 1` と
`schema_migrations` の v1 行を作った後、同じトランザクションで現行の
`SCHEMA_VERSION` まで migration を適用する。`SCHEMA_V1` は凍結し、将来の変更は
`MIGRATIONS` に 1 版ずつ追加する。v2 では `sessions.observed_until` を追加する。

既存 DB は `user_version` を確認し、2 はそのまま開く。1 は `MIGRATIONS` を
適用して 2 へ移行する。3 以上はこのビルドより新しい schema として
`CoreError::Invalid` で拒否し、ファイルを変更しない。
1.0.0 未満の DB は存在しない前提で、0.x からの移行は行わない。

移行は `IMMEDIATE` トランザクション内で行い、ロック取得後に `user_version` を
再確認する。各ステップは SQL 実行、`schema_migrations` への記録、
`user_version` の更新を同じトランザクションで行い、失敗時はロールバックする。
`open_read_only` は移行せず、`SCHEMA_VERSION` と一致する DB だけを受け付ける。

schema を変更するときは `SCHEMA_VERSION` を上げ、`MIGRATIONS` に次の版を追加する。
`SCHEMA_V1` は変更しない。

## 7. クエリと性能

- 一覧は `photos` + `photo_context` のLEFT JOIN。`status IN ('present', 'replaced')` を対象に `captured_at_utc` 降順。
- 検索は `photo_context` / `photo_players` / `photo_tags` のEXISTS句。
- UIは `photo_index` / `photo_index_text` で一致する写真の軽量索引（`id`, `captured_at_utc`, `captured_month`, `captured_day`, `session_id`）を全件読み、表示範囲の写真だけを `photos_by_ids` で256枚ページ取得する。件数上限はない。
- `idx_photos_captured_id` はV5で `status IN ('present', 'replaced')` の部分インデックスへ更新した。100k合成DB（`photo_context` 5万行を含む）のrelease測定は索引61.5 ms、ページ0.72 ms。
- 圧縮キューの取得は `idx_jobs_claim`、新しい順の一覧は `idx_jobs_created` を使う。
- 推定リンクの `sessions_near` は `idx_sessions_started` と `idx_sessions_ended` の範囲検索を `UNION` する。写真×セッションの総当たりを避ける。
- UIは3秒ごとに `library_revision`、`daemon_errors`、失敗ジョブを読む。`library_revision` が変わるとページキャッシュを捨てて一覧を再構築する。
- 未検証の追加インデックス候補:
  - `photo_players(display_name COLLATE NOCASE)`
  - `photo_context(world_name)`
- 全文検索（world / player / tag）は `LIKE '%...%'` のままで、先頭ワイルドカードのため索引を使わない。10万件規模では体感差がないことを確認済み。将来はFTS5（`photo_context` / `photo_players` / `photo_tags` の外部コンテンツ表）への置き換えを検討する。
- プランナ統計は `Db::optimize()`（`ANALYZE`）で更新する。デーモンは初回スキャン完了後、`--once` の実行後、シャットダウン時に呼ぶ。統計がないと最新順の索引スナップショットは `idx_photos_move_match` + 一時Bツリーを選ぶ（20万件で0.270秒）。統計後は `idx_photos_captured_id` を使い、0.013秒。素の `PRAGMA optimize` はサンプリング統計のため索引選択が改善しないため使わない。20万件の `ANALYZE` は約0.14秒で、走査ループ内では呼ばない。

## 8. バックアップ

- DBをバックアップする場合は、WAL/SHMを含めずにSQLiteの `.backup` を使うか、アプリ終了後に `library.db` をコピーする。
- サムネイルは再生成可能。バックアップ必須ではない。
- AI の推論結果は DB に含まれる。プラグイン本体とモデルファイルは
  `plugins/` 配下にあり、ZIP / manifest / モデルから再取得できる。
- 写真ファイルとログはDBに含まれない。
