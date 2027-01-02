# CoXAgent — SPEC

> Phiên bản spec: 1.0 · Cập nhật: 2026-12-23 · Tiến độ chi tiết: dashboard hub + `git log`

Nền tảng đội phần mềm tự hành: một team agent (BA/PO/SM/SA/PD/DEV/TEST/DOCS/reviewer) nhận backlog, tự design → code → test → review → merge → release → docs, người giữ các cổng quyết định. Chạy local-first trên subscription LLM sẵn có của người dùng — không đốt API token theo lượt.

**Claude:** đọc file này và `CLAUDE.md` đầu mỗi phiên. Chỉ làm phase được giao. Có gì chưa rõ thì hỏi trước khi code. Mọi thay đổi hành vi phải kèm test; mọi luật mới phải có gate máy cưỡng chế (xem §4).

---

## Mục lục
1. Mục tiêu và phạm vi
2. Yêu cầu chức năng
3. Yêu cầu phi chức năng
4. Luật kiến trúc (được gate cưỡng chế)
5. Các phase và tiêu chí hoàn thành
6. Quy trình mỗi phase
7. Câu hỏi còn mở

---

## 1. Mục tiêu và phạm vi

### Mục tiêu
Một công ty nhỏ trỏ CoXAgent vào repo của họ, trong 30 phút có PR đầu tiên, và sau một sprint tin được con số "done" nó báo — đủ để thay thế cụm Jira + CI babysitter + junior maintenance + báo cáo tuần.

### Trong phạm vi (v3)
- Trust: mọi "done" đối chiếu được với lời hứa (AC, nhãn SEC, ranh giới project).
- Reliability: engine chết không làm hệ mù; luôn có failover + alert ra ngoài.
- Onboarding hội thoại 0-LLM (`/add`, `/new`) + lễ tân model nhỏ nhúng sẵn.
- ROI đo bằng ticket giao được (không phải cycle).
- Multi-repo per-service PR (hoàn thiện CXA-F420).

### Ngoài phạm vi (v3)
- Billing/payments trong hub (skeleton F450/451 đóng băng — bán seat ngoài sản phẩm).
- E2EE chat (thiết kế đã bàn 2026-08; chờ nhu cầu multi-user thật).
- Marketplace role/quy trình — v4, sau khi roles-as-data có người dùng ngoài.

---

## 2. Yêu cầu chức năng

| ID | Yêu cầu |
|---|---|
| F-01 | `/add <path\|git-url>` trong chat chung tạo project không cần LLM; tên tự suy; trả lời như hội thoại. ✅ 2026-12-23 |
| F-02 | Project mới (greenfield) có repo git thật từ phút 0; import có remote thì `auto_pr` bật sẵn. ✅ 2026-12-23 |
| F-03 | Preflight có mục "PR path": git off / thiếu repo / auto_pr off là cảnh báo nhìn thấy được. ✅ 2026-12-23 |
| F-04 | PR chỉ đóng được ticket khi reviewer xác nhận TỪNG AC; thiếu AC ⇒ verdict PARTIAL: merge được nhưng ticket mở, tự đẻ ticket nối (COX-F206). |
| F-05 | PR nhãn SEC mà diff không chạm bề mặt bị flag ⇒ từ chối (chống SEC-commit rỗng #892/#893). |
| F-06 | Ticket của project nào, diff phải nằm trong codebase project đó (chống vụ MYP-B001…8 sửa vào hub). |
| F-07 | Engine chết auth ⇒ tự chuyển role chịu được sang BYOK key / model local; đồng thời alert ra kênh ngoài (email/push) trong ≤ 5 phút. |
| F-08 | Ticket PARKED quá N tuần ⇒ PO nhận một quyết định gộp (giữ/bỏ), không mục nát vô hạn (46 con hiện tại). |
| F-09 | Dashboard ROI: ticket/ngày, cost/ticket giao được, lead time Ready→PR→merge, breakdown giờ theo stage (COX-F004). |
| F-10 | Free-text onboarding ("quản lý repo này đi: …") hiểu được bằng model ≤ 500 MB nhúng sẵn (Harxes + gguf), không cần engine ngoài. |
| F-11 | Service trong project multi-repo mở PR vào ĐÚNG repo của nó; thêm service không cần restart hub. |
| F-12 | `/add` expand được `~` ✅ 2026-12-24; báo tiến độ clone còn ⬜. |

## 3. Yêu cầu phi chức năng

| ID | Yêu cầu |
|---|---|
| NF-01 | Time-to-first-PR (repo có remote + engine đã login) < 30 phút, đo từ `/add`. |
| NF-02 | Cost/PR giao được < $2 ở cấu hình mặc định (role rẻ chạy haiku — ✅ cấu hình 2026-12-20). |
| NF-03 | Review không re-judge PR có head đứng yên (✅ 2026-12-22); không vòng lặp nào gọi LLM mà không có dedup theo trạng thái. |
| NF-04 | Hub sống qua reboot máy (launchd/login item), watcher tự nâng sống lại cùng hub. |
| NF-05 | Secret không nằm plaintext at rest trên macOS (keychain — ✅ COX-F208); không secret mới nào được vào git history (gate). |
| NF-06 | Mọi gate trong §4 xanh trên mọi commit vào main. |

---

## 4. Luật kiến trúc (được gate cưỡng chế)

Luật chỉ tồn tại khi có gate máy fail được — "agents tuân gate, không tuân văn xuôi":

| Luật | Gate |
|---|---|
| Application không gọi `std::process`/`std::fs` trực tiếp | `hexagonal_gate.rs` (grandfather chỉ teo) |
| File nguồn mới ≤ 500 dòng | `size_ratchet.rs` (✅ 2026-12-22, 107 file cũ grandfather) |
| Không gitlink / rác runtime trong index | `repo_hygiene_gitlinks.rs` (✅ mở rộng 2026-12-22) |
| Không function top-level trùng tên trong web/js | `web_global_scope_gate.rs` (✅ 2026-12-22) |
| Diff khớp lời hứa (AC / nhãn SEC / ranh giới project) | Phase A bên dưới — chưa có, là việc kế |
| SKILL.md đúng spec agentskills (name↔thư mục, desc ≤1024, chỉ known-keys, body ≤500) | `skill_spec_gate.rs` (✅ Phase H1) |

---

## 5. Các phase và tiêu chí hoàn thành

Trạng thái: ✅ xong · 🔶 đang làm · ⬜ chưa bắt đầu. Mỗi phase nhỏ, giao được độc lập, có tiêu chí quan sát được.

### Phase T0 — Nền vệ sinh ✅ (2026-12-20 → 22)
Gates size/junk/js-scope; dọn version rewind (2.23→2.38, release_cut self-heal theo tag); keychain BYOK; 2 vít cost (review-dedup, docs cadence); 3 nút UI chết vì JS shadowing.

### Phase T1 — Onboarding hội thoại, phần 0-LLM ✅ (2026-12-23)
`/add`/`/new` deterministic; greenfield git init; display_name; auto_pr khi import có remote; preflight PR-path. Test sống trên hub thật (project `dem`, đã dọn).

### Phase A — Trust gates ✅ (2026-12-23 → 24) · A4 bổ sung sau lava-test
- **A4 · Forge-less containment** ✅ v1 2026-12-24: lava test lộ lỗ — không remote ⇒ không PR ⇒ A1–A3 không chạy, và chính ENGINE tự tay `git commit` nên không code Rust nào đứng giữa được. Cơ chế đúng duy nhất là git hook: onboard (greenfield + import) cài `.git/hooks/pre-commit` deterministic — chặn conflict markers + secret literal (private key / sk- ghp- xox / AKIA / password=). Không đè hook sẵn có. Kèm cùng đợt: spend.unmetered_runs (run Copilot hết giả dạng \$0-miễn-phí), grade A đòi errors==0 (hết A đều kiểu lava), pause/stop clear desired của CHỦ run (hub restart hết dựng project dậy).
- **A1 · SEC-diff gate** (F-05) ✅ 2026-12-23: `sec_diff_gate.rs` thuần + cắm trước engine trong review loop (từ chối = 0 token). Fixture là chính #892 (diff rỗng) và #895 (lạc đề); fix thật chạm path finding nêu thì qua; finding không nêu path chỉ áp luật diff-rỗng.
  **Hoàn thành khi:** tái hiện #892 trên fixture ⇒ verdict từ chối kèm lý do nêu bề mặt thiếu; PR SEC thật (xóa secret) vẫn qua. — đạt, 5 test.
- **A2 · Project-boundary gate** (F-06) ✅ 2026-12-23: luật repo-aware trong `project_boundary.rs` — ticket của project có repo KHÁC repo đang review ⇒ request-changes nêu cả hai repo. Chốt khi làm: so theo REPO chứ không theo alias, vì COX + CXA chung một repo là hợp lệ (hai máy một codebase); map thiếu alias ⇒ cho qua, map dựng từ registry hub ngay trong build_project (serve đơn-project ⇒ map rỗng, gate ngủ).
  **Hoàn thành khi:** fixture mô phỏng MYP-vào-hub bị chặn; ticket hub chạm hub qua bình thường. — đạt, 5 test.
- **A3 · Delivery integrity** (F-04) ✅ 2026-12-24: review prompt nhận AC + chấm từng tiêu chí; verdict thứ ba `partial` — code sạch vẫn merge, record review là "partial" (audit không đọc mảnh vỡ thành done), comment PR liệt kê AC thiếu, và SAU merge tự file ticket nối mang đúng các AC đó làm checklist (priority High, dup-tolerant). Chốt khi làm (đảo Q1): ticket gốc ĐÓNG bình thường, lời hứa sống trong ticket nối — giữ ticket gốc mở sẽ khiến DEV pull lại gây đúp việc với ticket nối. Partial mà thiếu danh sách ⇒ coi toàn bộ checklist chưa đạt.
  **Hoàn thành khi:** replay skeleton F013 trên fixture ⇒ PARTIAL + ticket nối đúng AC thiếu; ticket giao đủ đóng bình thường; 2 tuần sau khi bật không có skeleton mới lọt. — logic ship + 1217 test lib xanh; vế "2 tuần không skeleton" đo sau khi bật agents.

### Phase B — Reliability 🔶 (B1/B2/B3 phần máy ✅ 2026-12-24 · còn phần cần người + đo thật)
- **B1 · Failover thật** (F-07) ✅ phần máy: FailoverEngine vốn đã né tường auth/quota — mọi outage chết vì chain rỗng/chết, không phải vì thiếu cơ chế. Đã chữa config cxc/oneteam (model bizbrain chết → claude/sonnet + fallback `opencode ollama/llama3.2:3b`, cox có từ 20/12) và preflight thêm mục "Engine failover" (chain rỗng = warn). Còn lại: đo thật bằng kill OAuth giả lập (chờ bật agents).
- **B2 · Alert ra ngoài** (F-07) ✅ phần máy: notifier webhook durable (CXA-F235) có sẵn; preflight thêm mục "Outage alerts" (thiếu webhook_url = warn, URL hiển thị host-only vì path Slack/Discord mang token). Chờ Q3: @steve chọn đích webhook rồi set `workflow.webhook_url`.
- **B3 · Hub bất tử** (NF-04) ✅: LaunchAgent `com.coxagent.hub` (KeepAlive + RunAtLoad + throttle 15s) thay job tay — sống qua crash lẫn reboot; hub đã boot lại dưới nó, 3 project paused. Còn mở: bug app-shell desktop chết lặng (headless không bị — nghi WKWebView wrapper), truy khi quay lại dùng app.
  **Hoàn thành khi (cả B):** tắt mạng OAuth 1 giờ ⇒ role rẻ vẫn chạy local model, điện thoại nhận alert, không cycle nào silent-fail; reboot máy ⇒ hub tự về trong 2 phút. — vế reboot đạt theo thiết kế LaunchAgent; hai vế đầu đo khi agents bật + webhook set.

### Phase C — Un-park + ROI ⬜
- **C1** (F-08): vòng đời parked — quá hạn ⇒ gom vào một phiên quyết của PO (giữ → rescue có ngân sách / bỏ → rejected có lý do).
- **C2** (F-09) ✅ API 2026-12-24: `Ticket.resolved_at` (stamp tại merge-sync — điểm giao hàng duy nhất) + `flow_metrics()` thuần (delivered 7/14d, velocity, lead-time median, PR→verdict median, cost/delivered — None khi toàn unmetered, runway_days cho C119) + `GET /flow-metrics`. 🔶 2027-01-02: thêm **rework-pressure** (`open_prs`, `open_prs_needing_rework`, `open_prs_stuck`, `open_rework_rate`) — proxy DẪN đọc thẳng `pr_fix_attempts` live, đo áp lực review↔fix trên PR đang mở; đây là chỉ số chất-lượng-output mà kế hoạch kinh doanh gọi là sống-còn. Còn ⬜: (a) chỉ số LAGGING "merged without rework" all-time — chốt tại merge-sync (điểm giao duy nhất, nơi `resolved_at` stamp & `pr_fix_attempts` bị drop) đọc attempts==0; (b) tile Overview thay scorecard headline (kèm e2e goldens).
  **Hoàn thành khi:** backlog cox về < 10 parked; dashboard trả lời được "tuần này giao mấy ticket, mỗi cái bao nhiêu tiền" bằng một màn hình.

### Phase D — Lễ tân model nhúng ⬜ (F-10)
Qwen2.5-0.5B-Instruct Q4 (~350 MB) chạy trong Harxes; nhiệm vụ duy nhất: intent + slot (add/new/hỏi đáp điều hướng) rồi giao cho đường deterministic; engine thật đảm nhận phần cần não.
**Hoàn thành khi:** máy chưa login engine nào, gõ "quản lý giúp repo ~/code/foo nhé" ⇒ project ra đời; câu ngoài phạm vi ⇒ trả lời "cần engine, bấm đây để login" chứ không bịa.

### Phase E2 — Mobile lane 🔶 (thêm 2026-12-24, sau câu hỏi simulator)
Agents đã điều khiển được simulator qua shell (simctl/xcodebuild/adb/gradle) và F3 check-AC chạy được trên simulator ngay. First-class cần: (1) ✅ 2026-12-24 `mobile_tests.rs`: gate test nhận diện repo iOS/Android ở root, `ios/`, `android/` và chạy cả hai suite (xcodebuild test trên simulator, swift test, gradlew test). Repo Flutter chỉ chạy `flutter test`/`dart test` từng package, không đụng native. Chỉ chạy scheme có test và khi máy có simulator/SDK; thiếu thì bỏ qua kèm cảnh báo. Android mới chạy unit test JVM; test trên emulator thì ticket tự khai `check:`; (2) 🔶 2026-12-24: khi project không có gì để deploy, ticket UI vừa xong được build, chạy trên máy ảo riêng của CoXAgent (iOS simulator + Android emulator, native lẫn Flutter), chụp màn hình đầu, PD chấm một lần cho cả hai nền tảng và ảnh gắn vào ticket (`app_shot/`, `visual_qa_app`). Chốt khi làm: không mượn máy ảo của người dùng, vì có thể khoá PIN hoặc đang được phiên khác dùng; màn hình trắng thì chờ tới ~80 s rồi mới coi là lỗi thật. Còn ⬜: so ảnh golden, đi tới đúng màn hình của ticket; (3) TEST role launch + đọc accessibility tree.

### Phase E — Multi-repo hoàn chỉnh ⬜ (F-11, spec CXA-F420 có sẵn)
Per-service forge + PR đúng repo; thêm service không restart; scan service ngay trong `/add` khi phát hiện monorepo/nhiều remote.

### Phase F — Ngon hơn một phiên Claude 🔶
Luận đề: không đọ phán đoán từng quyết định với một phiên Claude mạnh — thắng bằng tổ chức biết học. Bốn cơ chế:
- **F1 · Post-mortem đẻ gate (luật)** ✅ 2026-12-24: mọi sự cố được mổ xẻ phải để lại một gate máy hoặc một lesson trong prompt — không có "rút kinh nghiệm" miệng. Đã chứng minh: 6 bug người bắt trong T0–A ⇒ 6 gate (size, junk, js-scope, SEC-diff, boundary, AC-partial). Ghi thành luật ở §6.
- **F2 · Leo thang deep-session** ✅ 2026-12-24: ticket PARKED hết 3 lần retry ⇒ một cú gọi ở ĐỈNH thang model với brief đầy như một phiên người: lời hứa của ticket (desc + AC), design đã fail, lessons của team, lát repo map. Một cú đắt đúng chỗ thay mười cú rẻ sai chỗ.
- **F3 · AC chạy được** ✅ 2026-12-24: AC chứa `` `check: <lệnh>` `` (hoặc dòng bắt đầu `check:`) được CHẠY THẬT trong worktree merged ở gate pre-merge — fail là chặn merge nêu đúng tiêu chí; không có runner thì báo "không verify được", không bao giờ vẫy tay cho qua. Chạy qua run_check (sh -c, cùng heavy-slot + low-priority với test suite — không thêm quyền). Mobile ăn free: `check: xcodebuild test …` / `./gradlew connectedAndroidTest` chạy được ngay.
- **F4 · Best-of-N cho ticket khó** 🔶 (core 2027-01-02): 2–3 nhánh giải song song bằng role rẻ, test thật làm giám khảo, lấy nhánh xanh. Mua bề rộng mà phiên đơn không dám đốt. ✅ core thuần `best_of_n.rs`: `select_best(&[Candidate])` chọn theo TÍN HIỆU THỰC THI (build + full-suite regression + `check:` AC + gates sạch), tie-break diff nhỏ nhất rồi id thấp nhất (deterministic); không có nhánh xanh ⇒ `NoGreen` giao F2 repair, không bao giờ merge nhánh đỏ. Khác `resolve_competing` (dedup theo độ phủ file): đây N nhánh chủ động, giám khảo là test. ⬜ còn wiring: runner spawn N leg song song (cần engine sống) rồi nạp outcome vào selector.
  **Hoàn thành khi (F tổng):** chuỗi 2 tuần agents chạy với cost/PR < $2 mà KHÔNG có bug lớp đã-có-gate nào tái diễn; ≥ 1 ticket parked được deep-session cứu sống end-to-end.

### Phase G — Enterprise 🔶 (thêm 2026-12-24)
Mục tiêu: đội bảo mật và vận hành của một công ty lớn duyệt cho cài, không cần ngoại lệ.

Đã có, đối chiếu trong code: SSO OIDC và nhóm sang quyền, 2FA, phân quyền theo space, audit có chuỗi hash, Helm, backup định kỳ, TLS tới Postgres.

- **G1 · Vệ sinh repo** 🔶: ✅ bỏ session, chat, backup khỏi git và gate chặn; ✅ sửa luật quét token Slack không bao giờ khớp. ⬜ (người) đổi mật khẩu Postgres đã nằm trong lịch sử public, bật mật khẩu MongoDB, chỉ mở cổng DB cho máy cần; ⬜ (người) chọn repo public hay private.
- **G2 · Phiên và audit** ✅ 2026-12-24: một thời hạn đăng nhập cho cookie và máy chủ (`COXAGENT_SESSION_HOURS`, trước đó máy chủ giữ 30 ngày); audit chảy ra file JSON từng dòng cho SIEM (`COXAGENT_AUDIT_STREAM_FILE`).
- **G3 · Vòng đời tài khoản** 🔶: ✅ 2026-12-25 khoá user: mọi phiên và token cá nhân chết ngay ở request kế tiếp, trên mọi hub chung database; đổi mật khẩu đăng xuất mọi thiết bị khác; token cá nhân theo quyền hiện tại của chủ. ✅ không ai cấp hay đụng được quyền cao hơn mình; link mời không ghi đè tài khoản có sẵn. ⬜ SCIM 2.0 tạo và khoá user từ IdP; ⬜ bắt buộc 2FA theo space.
- **G4 · Bí mật** ⬜: API key và token forge mã hoá khi lưu, khoá lấy từ KMS hoặc file; không còn mật khẩu mặc định trong script.
- **G5 · Chuỗi cung ứng** ⬜: SBOM và chữ ký cho mỗi bản phát hành; `SECURITY.md`, `LICENSE`.
- **G6 · Vận hành** ⬜: đo RPO và RTO bằng diễn tập khôi phục thật; hub khởi động dưới 60 giây với 5 project (đo 2026-12-24: hơn 4 phút khi máy quá tải); nâng cấp có lùi bản.
- **G7 · Chi phí** ⬜: trần chi tiêu cứng theo space, chặn trước khi gọi engine chứ không chỉ cảnh báo.
- **G8 · Giấy tờ** ⬜ (người): SOC 2, DPA, pentest bên thứ ba. Chỉ làm khi có khách đòi.

**Hoàn thành khi:** trả lời được một bảng câu hỏi bảo mật chuẩn (CAIQ Lite) mà mọi câu "có" đều trỏ tới một gate hoặc test.

### Phase H — Skill & agent-contract hygiene 🔶 (học từ chuẩn mở agentskills + CLI-Anything, 2027-01-02)
Luận đề: skills/prompt-contract là mặt DUY NHẤT trong repo có "luật" (SKILL.md phải đúng khuôn) mà §4 chưa có gate cưỡng chế — đúng chỗ hở. Chuẩn mở Agent Skills (agentskills.io) cho sẵn format; cái họ thiếu mà mình mạnh là gate. Ý lớn "chấm theo artifact, không tin exit code" của CLI-Anything thì mình ĐÃ có (F3 chạy `check:` thật + A1–A3 + `gate_feed` chỉ graded khi evidence tươi) — không làm lại.
- **H1 · SKILL.md conformance gate** ✅ 2027-01-02: `crates/app/tests/skill_spec_gate.rs` thuần, quét `git ls-files .claude/skills/**/SKILL.md`, fail khi: `name` vắng / không khớp tên thư mục / không lowercase-hyphen / >64; `description` vắng/rỗng / >1024; frontmatter có key lạ ngoài tập {name, description, allowed-tools, metadata, compatibility, license}; có `version` top-level (spec để version dưới `metadata`); `allowed-tools` khai dạng YAML list thay vì string cách-space (interop-bug đã biết); body sau frontmatter >500 dòng. Không đổi khuôn sẵn có — 6 skill gitnexus xanh ngay; chỉ đóng băng bằng test như `size_ratchet.rs`. Mở rộng NF-06 sang skills.
  **Hoàn thành khi:** commit 1 SKILL.md `name` lệch thư mục ⇒ test đỏ nêu đúng lý do; mọi skill hiện có xanh. — đạt.
- **H2 · `allowed-tools` cưỡng chế runtime** ⬜: H1 đã chuẩn hoá cú pháp (advisory); bước kế cắm vào Skill-tool/subagent để thật sự scope quyền tool — khớp mạch an ninh "engine tự `git commit`". Chốt khi làm: mặc định đóng, skill phải tự khai mới mở.
- **H3 · Audit skill ngoài (untrusted)** ⬜: skill tải ngoài repo = untrusted code + untrusted instruction (prompt-injection + script chạy với quyền tool). Chuẩn không có sandbox; mitigation được công nhận: nguồn tin cậy + đọc script trước khi cài. Ghi lesson vào prompt + luật "không cài skill ngoài mà chưa đọc bundled script".
- **H4 · `skref` trong CI** ⬜ (chờ tiền đề @steve bật lại GitHub Actions): chạy validator chính chủ `skills-ref`/crate Rust `skref` như cổng cấu trúc thứ hai, độc lập parser của mình.

**Hoàn thành khi (H tổng):** mọi SKILL.md qua gate trên mọi commit vào main; thêm skill sai khuôn bị chặn tại test, không phải runtime.

### Phase M — Thương mại (chạy đè từ khi A xong)
M1 trang "CoXAgent tự build CoXAgent" lấy số từ C2 · M2 3–5 design partner (free 3 tháng đổi số liệu + quote) · M3 open-core split + Show HN/PH · M4 giá $49/seat hub.
**Hoàn thành khi:** M2 có 3 partner chạy > 2 tuần liên tục với time-to-first-PR < 30 phút không cần mình đứng cạnh.

### Tiền đề đứng ngoài phase (người giữ khóa: @steve)
- Rotate password Postgres + Redis (vẫn trong git history từ `a2b80f8c`).
- Bật lại GitHub Actions (gỡ `if: false`) sau khi sửa billing.
- Quyết số phận payments-skeleton #899–901 (đề xuất: revert).

## 6. Quy trình mỗi phase
**Luật post-mortem (F1):** mọi sự cố sau khi hiểu rõ phải để lại đúng một trong hai: gate máy mới (test fail được) hoặc lesson ghi vào prompt/SPEC — PR vá sự cố mà thiếu cả hai thì chưa xong việc.

Build sạch → test per-crate (không `--workspace` dưới rtk) → clippy 0 error → e2e nếu chạm UI → mọi gate §4 xanh → commit (ghi "Chốt khi làm" vào spec nếu có quyết định mới) → push → hub tự nâng → **verify sống trên hub thật** → cập nhật trạng thái phase trong file này.

## 7. Câu hỏi còn mở
- ~~Q1~~ chốt 2026-12-24 tại A3: PARTIAL auto-merge được; ticket gốc đóng, ticket nối giữ lời hứa.
- Q2: model nhúng ship trong app bundle (+350 MB installer) hay tải lần đầu? (đề xuất: tải lần đầu có progress, giữ installer nhẹ)
- Q3: alert kênh nào trước — email (Gmail connector của @steve) hay webhook generic? (đề xuất: webhook generic, email là một adapter)
