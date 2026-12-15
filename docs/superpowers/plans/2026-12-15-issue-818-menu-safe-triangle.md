# #818 右クリックメニューのサブメニュー斜め移動 (safe triangle) 実装計画

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `PopupMenu` のサブメニューに safe triangle を実装し、斜め移動中に親メニューの別項目へ hover してサブメニューが閉じる誤操作を防ぐ。

**Architecture:** `gpui-kit` fork の `crates/component/src/menu/popup_menu.rs` に、`PopupMenu` ごとのカーソル位置履歴、保留中の hover 行、300ms の猶予タイマーを追加する。三角形の判定は純粋関数にし、ルート surface の `on_mouse_move` と各行の `on_hover` から使う。fork を `vrc-100-trial` に push し、PhotoN 側は `Cargo.toml` の patch rev と `Cargo.lock` だけを更新する。

**Tech Stack:** Rust (edition 2024), gpui-kit fork (`gpui-component`), gpui-fast, GPUI Visual test context.

**Spec:** `docs/superpowers/specs/2026-12-15-issue-818-menu-safe-triangle-design.md`

## Global Constraints

- 猶予時間は 300ms（`Duration::from_millis(300)`）、底辺の上下余白は各 16px（`px(16.)`）。
- 三角形は直前のカーソル位置を頂点、サブメニューの手前側の辺の上下に 16px 余白を足した2点を底辺とする。
- 三角形外への移動は即時切り替え、三角形内のマウス移動は 300ms タイマーをリセットする。
- サブメニュー進入、クリック、キーボード操作で保留とカーソル履歴を解除し、後のタイマーで選択が変わらないようにする。
- 右開き・左開き・上下反転・RTL で同じ計算になるよう、実測 `bounds` と左右の幾何で判定する。
- PhotoN のアプリ向け API は変更しない。上流 PR は出さない。
- fork の作業ディレクトリ: `/home/tommyz7/work-saeki/gpui-kit-fork-v100`（branch `vrc-100-trial`）。
- fork の検証: `cargo test -p gpui-component --features gpui-fast,test-support --lib --locked`。
- PhotoN の docs とコードは別 PR。Release / 配布操作はしない。

## Review Focus

- 背の低いサブメニュー（1〜2項目）でも、底辺の上下 16px 余白を含む三角形で斜め移動が保留されること。
- 上下に反転した位置・左開きのサブメニューでも同じ三角形が使われ、右開き専用の座標仮定がないこと。
- 三角形内で停止した後、タイマー満了前に再度動いた場合、元の期限では切り替わらず 300ms が再測定されること。
- 保留中にサブメニューへ入った場合、保留行が選択されずサブメニューが開いたまま保たれること。
- 保留中のクリックや矢印キー操作が、古いタイマーに上書きされず、保留中に操作した選択が維持されること。

---

### Task 1: 三角形の幾何と単体テスト

**Files:**
- Modify: `crates/component/src/menu/popup_menu.rs`（定数・純粋関数・`mod tests`）
- Test: `crates/component/src/menu/popup_menu.rs` の `mod tests`

**Interfaces:**
- Produces: `const SAFE_TRIANGLE_GRACE: Duration = Duration::from_millis(300);`
- Produces: `const SAFE_TRIANGLE_PADDING: Pixels = px(16.);`
- Produces: `fn point_in_safe_triangle(cursor: Point<Pixels>, apex: Point<Pixels>, submenu_bounds: Bounds<Pixels>, side: Side) -> bool`

- [ ] **Step 1: 失敗する幾何テストを書く**

`mod tests` に、右開き・左開き・上下反転・短いサブメニューの余白を検証するテストを追加する。例:

```rust
#[test]
fn safe_triangle_defers_inside_and_rejects_outside() {
    let submenu = Bounds::new(point(px(300.), px(100.)), size(px(120.), px(120.)));
    let apex = point(px(220.), px(110.));
    assert!(point_in_safe_triangle(point(px(260.), px(150.)), apex, submenu, Side::Right));
    assert!(!point_in_safe_triangle(point(px(220.), px(160.)), apex, submenu, Side::Right));
}

#[test]
fn safe_triangle_pads_short_submenus_and_works_on_the_left_and_flipped() {
    let short = Bounds::new(point(px(300.), px(100.)), size(px(120.), px(26.)));
    let apex = point(px(220.), px(110.));
    assert!(point_in_safe_triangle(point(px(280.), px(105.)), apex, short, Side::Right));
    assert!(point_in_safe_triangle(point(px(280.), px(140.)), apex, short, Side::Right));

    let flipped_left = Bounds::new(point(px(100.), px(-40.)), size(px(120.), px(26.)));
    let apex = point(px(280.), px(-30.));
    assert!(point_in_safe_triangle(point(px(240.), px(-5.)), apex, flipped_left, Side::Left));
    assert!(!point_in_safe_triangle(point(px(260.), px(-80.)), apex, flipped_left, Side::Left));
}
```

- [ ] **Step 2: テストを実行して失敗を確認する**

Run: `cargo test -p gpui-component --features gpui-fast,test-support --lib safe_triangle --locked`
Expected: `point_in_safe_triangle` 未定義で FAIL。

- [ ] **Step 3: 幾何関数を実装する**

`popup_menu.rs` に定数と次を実装する。手前辺は `Side::Right` なら `submenu_bounds.left()`、`Side::Left` なら `submenu_bounds.right()`。底辺 2 点の y は `top() - SAFE_TRIANGLE_PADDING` と `bottom() + SAFE_TRIANGLE_PADDING`。点が三角形の内部または辺上にあるとき true を返す符号付き面積判定を使う（`Pixels` は `f32::from` で数値化する）。

- [ ] **Step 4: テストを実行して合格を確認する**

Run: `cargo test -p gpui-component --features gpui-fast,test-support --lib safe_triangle --locked`
Expected: PASS。

- [ ] **Step 5: コミット**

```bash
git add crates/component/src/menu/popup_menu.rs
git commit -m "feat(menu): add safe triangle geometry for submenus"
```

### Task 2: PopupMenu の状態・カーソル履歴・hover 保留

**Files:**
- Modify: `crates/component/src/menu/popup_menu.rs`（`PopupMenu` のフィールド、ルート surface の `on_mouse_move`、`render_item` の `on_hover`）
- Test: `crates/component/src/menu/popup_menu.rs` の `mod tests`

**Interfaces:**
- Consumes: Task 1 の `point_in_safe_triangle` / 定数
- Produces: `PopupMenu` の内部状態（`pointer_last: Option<Point<Pixels>>`, `pointer_previous: Option<Point<Pixels>>`, `deferred_hover: Option<usize>`, `deferred_task: Option<Task<()>>`, `defer_generation: u64`）
- Produces: `fn record_pointer_position(&mut self, position: Point<Pixels>)`
- Produces: `fn pointer_apex(&self, current: Point<Pixels>) -> Option<Point<Pixels>>`
- Produces: `fn cursor_in_safe_triangle(&self, cursor: Point<Pixels>, cx: &App) -> bool`
- Produces: `fn on_surface_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>)`
- Produces: `fn hover_item(&mut self, ix: usize, clickable: bool, is_submenu: bool, hovered: bool, window: &mut Window, cx: &mut Context<Self>)`

- [ ] **Step 1: 失敗する hover 保留テストを書く**

既存の `open_submenu` 方式に合わせたテスト用メニュー（親: 先頭項目 / サブメニュー行 / 下の項目、サブメニュー: 3項目）をヘルパーで開く。サブメニュー行の中央へ `simulate_mouse_move` して開いた後、下の項目の中央へ移動する。下の項目の中央が三角形内に入る座標で:

```rust
// 直前位置がサブメニュー行上、現在位置が下の行の中央（三角形内）。
// サブメニューは開いたまま、selected_index はサブメニュー行のまま。
assert_eq!(menu.read_with(cx, |menu, _| menu.selected_index), Some(1));
assert!(menu.read_with(cx, |menu, _| menu.active_submenu().is_some()));
```

三角形外（親メニューの左端寄りを真下に移動）では即座に下の行へ切り替わることも同じテストまたは隣のテストで確認する。

- [ ] **Step 2: テストを実行して失敗を確認する**

Run: `cargo test -p gpui-component --features gpui-fast,test-support --lib menu_safe_triangle --locked`
Expected: 現行の即時 `selected_index` 更新により FAIL。

- [ ] **Step 3: 状態とカーソル履歴を実装する**

`PopupMenu::with_focus_handle` で新フィールドを初期化する。`record_pointer_position` は同じ座標を無視して `pointer_previous = pointer_last; pointer_last = Some(position)` とする。`pointer_apex(current)` は `pointer_last == Some(current)` なら `pointer_previous`、それ以外は `pointer_last` を返す（どちらのリスナー順でも直前位置を使えるようにする）。`cursor_in_safe_triangle` は `active_submenu()` の実測 `bounds` が正のサイズを持つとき、`side_of(bounds, self.bounds)` と `pointer_apex(cursor)` で Task 1 の判定を呼ぶ。

- [ ] **Step 4: hover とルート surface を配線する**

`render()` のルート surface に `.on_mouse_move(cx.listener(Self::on_surface_mouse_move))` を追加する。`on_surface_mouse_move` は `record_pointer_position(event.position)` を行い、保留中なら三角形内で保留維持、外れたら保留を解除してその行を選択する。`render_item` の `on_hover` の選択処理を `hover_item` に移し、hover 開始時は「別行が選択中にサブメニューが開いていて三角形内」なら `selected_index` を変えず `deferred_hover = Some(ix)` にする。それ以外は従来どおりフォーカス処理と `selected_index = Some(ix)` を行う。hover 解除時は保留中の行なら保留だけを解除する（カーソル履歴は消さない）。

- [ ] **Step 5: テストを実行して合格を確認する**

Run: `cargo test -p gpui-component --features gpui-fast,test-support --lib menu_safe_triangle --locked`
Expected: PASS（タイマーはまだ未実装で、移動だけで保留・即時切替を確認）。

- [ ] **Step 6: コミット**

```bash
git add crates/component/src/menu/popup_menu.rs
git commit -m "feat(menu): defer submenu hover inside the safe triangle"
```

### Task 3: 300ms 猶予タイマーと移動によるリセット

**Files:**
- Modify: `crates/component/src/menu/popup_menu.rs`
- Test: `crates/component/src/menu/popup_menu.rs` の `mod tests`

**Interfaces:**
- Consumes: Task 2 の状態と `hover_item` / `on_surface_mouse_move`
- Produces: `fn schedule_deferred_hover(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>)`
- Produces: `fn cancel_deferred_hover(&mut self)`

- [ ] **Step 1: 失敗するタイマーテストを書く**

1. 三角形内の下の行へ hover して保留した後、`cx.background_executor().advance_clock` 相当で 300ms 進める（`cx.executor().advance_clock(Duration::from_millis(300))` とフレーム描画）と、下の行が選択されてサブメニューが閉じることを確認するテスト。
2. 200ms 進めた後に三角形内で少し移動し、さらに 200ms 進めてもまだ保留中、最後に 100ms 進めると切り替わることを確認するテスト。

```rust
// 保留開始 -> 200ms -> 三角形内で移動 -> 200ms: まだ submenu が開いている。
// -> 100ms: 下の行が選択されている。
```

- [ ] **Step 2: テストを実行して失敗を確認する**

Run: `cargo test -p gpui-component --features gpui-fast,test-support --lib menu_safe_triangle --locked`
Expected: タイマー未実装で 300ms 後に切り替わらず FAIL。

- [ ] **Step 3: タイマーを実装する**

`schedule_deferred_hover` は世代番号をインクリメントし、`deferred_hover = Some(ix)` を設定し、`cx.spawn_in(window, async move |this, cx| { cx.background_executor().timer(SAFE_TRIANGLE_GRACE).await; ... })` を `deferred_task` に保持する。満了時は世代と `deferred_hover` が一致するときだけ、対象がクリック可能な行であることを確認して `hover_item` と同じ選択処理を行う。`cancel_deferred_hover` は `deferred_hover = None`、`deferred_task = None`、世代番号を進める（Task の drop でキャンセルされる）。

タイマー開始は保留行 hover 時と、`on_surface_mouse_move` で保留中かつ三角形内のとき。三角形外の移動・保留行の hover 解除・操作クリアでは `cancel_deferred_hover` を呼ぶ。

- [ ] **Step 4: テストを実行して合格を確認する**

Run: `cargo test -p gpui-component --features gpui-fast,test-support --lib menu_safe_triangle --locked`
Expected: PASS。

- [ ] **Step 5: コミット**

```bash
git add crates/component/src/menu/popup_menu.rs
git commit -m "feat(menu): switch deferred hover after a 300ms grace period"
```

### Task 4: 保留解除（サブメニュー進入・クリック・キーボード）と左右反転の検証

**Files:**
- Modify: `crates/component/src/menu/popup_menu.rs`
- Test: `crates/component/src/menu/popup_menu.rs` の `mod tests`

**Interfaces:**
- Consumes: Task 2/3 の状態・タイマー
- Produces: `fn clear_safe_triangle(&mut self)`
- Produces: `fn clear_safe_triangle_in_chain(&mut self, cx: &mut Context<Self>)`

- [ ] **Step 1: 失敗する解除・左開きテストを書く**

- 三角形内の下の行へ hover して保留した後、サブメニュー内へ `simulate_mouse_move` し、300ms 進めてもサブメニュー行が選択されたままであること。
- 保留中に矢印キー（例: `SelectDown`）やクリック操作を行い、その後 300ms 進めても古い保留行へ戻らないこと。
- 左開きのサブメニュー（既存 `open_submenu(cx, 430.)` の部屋設定相当）でも斜め移動で閉じないこと。

- [ ] **Step 2: テストを実行して失敗を確認する**

Run: `cargo test -p gpui-component --features gpui-fast,test-support --lib menu_safe_triangle --locked`
Expected: 解除未実装のため、300ms 後に古い保留行へ切り替わって FAIL。

- [ ] **Step 3: 解除処理を配線する**

`clear_safe_triangle` は `cancel_deferred_hover` に加えて `pointer_last` / `pointer_previous` を `None` に戻す。`clear_safe_triangle_in_chain` は自分と親メニュー鎖へ再帰する。

- サブメニュー側（`self.parent_menu.is_some()`）の `on_surface_mouse_move` で親チェーンの `clear_safe_triangle_in_chain` を呼ぶ（親の保留だけ解除し、サブメニュー自身の保留処理は続ける）。
- `on_click`、`confirm`、`dismiss`、`select_up/down/left/right` の冒頭で `clear_safe_triangle_in_chain` を呼ぶ。クリック・キーボードの既存処理順は変えない。
- 既存の `a_disabled_submenu_does_not_open_on_hover` など既存テストを壊さないよう、無効行 hover 時は保留も選択もしない。

- [ ] **Step 4: テストを実行して合格を確認する**

Run: `cargo test -p gpui-component --features gpui-fast,test-support --lib --locked`
Expected: 全 lib テスト PASS（既存テスト含む）。

- [ ] **Step 5: fmt / clippy を実行する**

Run: `cargo fmt --all -- --check && cargo clippy -p gpui-component --features gpui-fast,test-support --lib --locked -- -D warnings`
Expected: 差分・警告なし。必要なら `cargo fmt --all` で整形してから再実行。

- [ ] **Step 6: コミット**

```bash
git add crates/component/src/menu/popup_menu.rs
git commit -m "fix(menu): clear deferred submenu hover on interactions"
```

### Task 5: fork の push と PhotoN の依存更新

**Files:**
- Modify: `/home/tommyz7/work/vrc-photo-manager/Cargo.toml`（`[patch.crates-io]` の `gpui-component` / `gpui-base` rev とコメント）
- Modify: `/home/tommyz7/work/vrc-photo-manager/Cargo.lock`
- Test: `scripts/check-gpui-patches.sh` と workspace 検証

**Interfaces:**
- Consumes: fork branch `vrc-100-trial` の新 commit SHA
- Produces: PhotoN の patch rev 更新

- [ ] **Step 1: fork を push する**

`/home/tommyz7/work-saeki/gpui-kit-fork-v100` で `git push origin vrc-100-trial` を実行し、`git rev-parse HEAD` の SHA を控える。既存の未コミット変更がないことを `git status --short` で確認してから push する。

- [ ] **Step 2: 実装ブランチを worktree で作る**

docs PR を main へマージした後、`main` を更新してから worktree を作る:

```bash
git worktree add ../vrc-photo-manager-818 -b feat/818-menu-safe-triangle
```

- [ ] **Step 3: Cargo.toml と Cargo.lock を更新する**

`[patch.crates-io]` のコメントを「#428（開アニメーション）と #818（safe triangle）」に更新し、`gpui-component` / `gpui-base` の `rev` を fork の新 SHA に揃える。その後 `Cargo.lock` を更新する（`cargo metadata --format-version 1` などで解決させ、`git diff Cargo.lock` で rev と checksum の変化だけを確認）。

- [ ] **Step 4: patch 解決とビルドを確認する**

Run: `bash scripts/check-gpui-patches.sh`
Expected: 全クレートが期待する fork repo / rev に解決され OK。

- [ ] **Step 5: workspace 検証を実行する**

Run: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: すべて PASS。

- [ ] **Step 6: コミットと PR**

```bash
git add Cargo.toml Cargo.lock
git commit -m "fix: pin gpui-kit fork with menu safe triangle (#818)"
```

PR を作成し、ラベル `enhancement` を付ける。CI と Release の bundle 状態を確認し、green 後にマージする。

### Task 6: 完了後の計画チェックボックス更新

**Files:**
- Modify: `docs/superpowers/plans/2026-12-15-issue-818-menu-safe-triangle.md`

- [ ] **Step 1: docs PR でチェックボックスを `- [x]` に更新する**
- [ ] **Step 2: CI green を確認してマージする**
