# شواهد و محدودیت‌ها — TITAN Control

**تاریخ بررسی زنده:** ۲۰۲۶-۱۲-۲۶، Asia/Tehran.
**روش:** GitHub REST API، Actions logs/artifacts، clone مستقل و detached روی SHA زندهٔ PR #3، بررسی مستقیم کد، فهرست Drive، و تاریخچهٔ Task. هیچ test یا Workflow در این مأموریت اجرا نشده است.

## برچسب‌ها

`[LIVE VERIFIED]` مشاهدهٔ مستقیم/قابل بازتولید در منبع زنده؛ `[OWNER CONFIRMED]` نیاز/مجوز مالک؛ `[HISTORICAL EVIDENCE]` سند تاریخی با زمان/دامنهٔ محدود؛ `[AGENT CLAIM]` گفتهٔ Agent بدون تأیید مستقل؛ `[ASSISTANT RECOMMENDATION]` پیشنهاد، نه نتیجه؛ `[UNKNOWN]` هنوز معلوم نیست.

## ماتریس ادعا و شاهد

| ادعا | برچسب | شاهد و زمان | محدودیت |
|---|---|---|---|
| مخزن اصلی `Mousapour-Lab/titan-control` و branch پیش‌فرض `main` است. | [LIVE VERIFIED] | `GET /repos/Mousapour-Lab/titan-control`, 2026-12-26؛ https://github.com/Mousapour-Lab/titan-control | وضعیت فقط زمان بررسی را نشان می‌دهد. |
| `main` روی `0011fc76670c8da8fa417dab4bfa1120adf2e8da` و PR #3 head روی `1cb3ffff039e0a37b453bb32f346cfba839ee2d9` است. | [LIVE VERIFIED] | branch API و PR API، 2026-12-26؛ https://github.com/Mousapour-Lab/titan-control/pull/3 | پس از زمان بررسی قابل تغییر است. |
| PR #3 باز، non-draft و merge نشده بود؛ چهار commit دارد و mergeable گزارش شده بود. | [LIVE VERIFIED] | PR API، `updated_at=2026-12-26T12:52:30Z`; لینک PR بالا | `mergeable` یک snapshot GitHub است، نه مجوز یا تأیید کد. |
| PR #3 مجموعاً سه فایل تغییر می‌دهد: دو Windows workflow و `main.slint`. | [LIVE VERIFIED] | PR files API: `.github/workflows/windows-ci.yml`, `.github/workflows/windows-screenshots.yml`, `apps/titan-desktop/ui/main.slint`; بررسی `git diff` با base | آخرین commit فقط Workflow GUI را تغییر داده؛ کل PR شامل تغییر UI/CI نیز هست. |
| PR #1 و #2 به ترتیب در `2026-12-25T12:47:42Z` و `14:39:01Z` merged شدند. | [LIVE VERIFIED] | Pulls API state=all، 2026-12-26 | ادغام به‌تنهایی scope یا رضایت مالک را اثبات نمی‌کند. |
| فهرست GitHub Releases خالی بود. | [LIVE VERIFIED] | Releases API، 2026-12-26 | فقط Releaseهای رسمی GitHub؛ artifactها جدا هستند. |
| ۱۱ صفحه/ID در `state.rs` تعریف شده است. | [LIVE VERIFIED] | `apps/titan-desktop/src/state.rs` در SHA `1cb3ffff...`, سطرهای 1–122 | تعریف route و test mapping به معنی پیاده‌سازی feature نیست. |
| فقط Overview و Hardware پنل داده‌محور دارند؛ ۹ صفحه placeholder است. | [LIVE VERIFIED] | `apps/titan-desktop/ui/main.slint` در SHA `1cb3ffff...`, حدود سطرهای 397–636 | ارزیابی براساس سورس است؛ با اجرای visual UI روی سخت‌افزار مالک یکی نیست. |
| Theme ثابت Vice City-inspired است؛ Theme Manager، Cyberpunk/R6S token sets، selector و TOML persistence یافت نشد. | [LIVE VERIFIED] | Slint `main.slint`, Rust `config.rs`, `main.rs` در SHA PR | عدم‌یافتن در فایل‌های بررسی‌شده؛ قابلیت ممکن است در commit آینده ساخته شود. |
| Settings TOML فقط سه فیلد `language`, `start_minimized`, `launch_at_startup` دارد. | [LIVE VERIFIED] | `apps/titan-desktop/src/config.rs` lines 8–74 | وجود config پایه، UI تنظیمات کامل یا Theme persistence نیست. |
| Windows provider از Windows API، WMI و NVML استفاده می‌کند. | [LIVE VERIFIED] | `apps/titan-desktop/src/providers/windows.rs` در SHA `1cb3ffff...`؛ Cargo deps `nvml-wrapper`, `windows-sys`, `wmi` | وجود call site تضمین نمی‌کند که driver/سخت‌افزار همهٔ مدل‌ها مقدار برگرداند. |
| CPU utilization، memory values، GPU model/utilization/memory/core temperature و motherboard/BIOS identity قابل جمع‌آوری‌اند. | [LIVE VERIFIED] | `providers/windows.rs` sections `GetSystemTimes`, `GlobalMemoryStatusEx`, NVML، WMI `Win32_BaseBoard`/`Win32_BIOS` | هر فیلد برای محیط‌های Windows/NVML/WMI و سخت‌افزار سازگار است؛ روی ماشین هدف مستقلاً verify نشده. |
| CPU temperature/power، memory temperature و fan RPM در کد صریحاً Unsupported/ناپشتیبانی شده‌اند. | [LIVE VERIFIED] | `providers/windows.rs`; `telemetry.rs` | به معنی اینکه هیچ سخت‌افزاری در دنیا این مقدار را ارائه نمی‌کند نیست؛ فقط مسیر فعلی محصول. |
| GPU driver version, GPU BIOS, power, clocks, fan RPM و Secure Boot/TPM در provider فعلی اثبات نشده‌اند. | [LIVE VERIFIED] | مرور provider/telemetry و source notes، 2026-12-26 | عبارت «اثبات نشده»؛ نه حکم عدم امکان Windows/NVIDIA API. |
| DNS benchmark، recording/FFmpeg، SQLite persistence، Theme Manager، PresentMon، NVAPI یا تغییر DNS در سورس بررسی‌شده دیده نشد. | [LIVE VERIFIED] | tree و `rg`/code review در SHA `1cb3ffff...` | scope بررسی مشخص است؛ نبود در branch آینده را ثابت نمی‌کند. |
| دو Windows CI اجرا موفق شده‌اند؛ ۲۱ تست در هر یک موفق بوده است. | [LIVE VERIFIED] | run push `51950410517`، run PR `51950415130`; https://github.com/Mousapour-Lab/titan-control/actions/runs/51950410517 و `/51950415130` | اجراهای تاریخی همان commit؛ در مأموریت مستندسازی دوباره اجرا نشدند. CI، تست بصری/hardware نیست. |
| Windows CI مراحل format/check/test/build/artifact upload را دارد. | [LIVE VERIFIED] | `.github/workflows/windows-ci.yml` و job logs دو run | هیچ Clippy، hardware verification یا capture مرحله‌ای در آن workflow دیده نشد. |
| GUI run `51811143975` در manifest `overall_probe_passed=true` و app exit 0 گزارش می‌کند، ولی shell step failure/exit 1 است. | [LIVE VERIFIED] | run https://github.com/Mousapour-Lab/titan-control/actions/runs/51811143975; artifact `17858658171`; full log/manifest | Manifest native `query user` exit code را نگه نداشته و log فقط exit نهایی step را دارد. |
| Artifact `51811143975` PNG واقعی Overview داشت؛ تصویر `1256×819`, SHA-256 `d6bf8581e1699fd9eba298acc43cc56f79d2bd6369d145cce5ecf1c10b875f64`; desktop `1024×768`, window از bounds خارج بود. | [LIVE VERIFIED] | `probe-window.png`, manifest و metadata پس از download/inspection | تصویر بریده است؛ Hardware screenshot وجود ندارد؛ PNG واقعی به معنی capture معتبر کامل نیست. |
| `app-stderr.log` run `51811143975` startup/config/event-loop INFO دارد و error ثبت نکرده است. | [LIVE VERIFIED] | artifact stderr، 662 bytes | نبود ERROR در stderr خطای Workflow را توضیح نمی‌دهد؛ logger ممکن است همهٔ خطاها را ثبت نکند. |
| Run `51950410386`، resolution request `1600×1000` را با `-2` رد کرد؛ desktop `1024×768`, window `1256×819`; nav/capture skip و PNG تولید نشد. | [LIVE VERIFIED] | run https://github.com/Mousapour-Lab/titan-control/actions/runs/51950410386; artifact `17913665936`, manifest | نتیجه مربوط به این runner/session است؛ رفتار همهٔ GitHub runners را generalize نکن. |
| `query.exe user` در run جدید code 1 داد با وجود active console و `user_interactive=true`. | [LIVE VERIFIED] | manifest run `51950410386` | command exit code لزوماً نشانگر نبود interactive session نیست؛ Workflow جدید diagnostic را از success gate جدا می‌کند. |
| انتقال `$LASTEXITCODE` پس از `query user` علت run قدیمی بوده است. | [UNKNOWN] | الگوی Workflow قدیمی، نبود exit code ثبت‌شده و run جدید با query code=1، در کنار step exit=1 | فرضیهٔ قوی است، نه علت run-specific اثبات‌شده؛ از آن به‌عنوان واقعیت قطعی استفاده نکنید. |
| CI هشدار actionها دربارهٔ پایان پشتیبانی Node.js 20 و اجرای Node.js 24 داشت. | [LIVE VERIFIED] | workflow logs runهای دسامبر ۲۰۲۶ | هشدار عامل failure Probe نیست؛ نیازمند update نسخه‌های Action/runner در کار آینده است. |
| Windows CI build/test را اثبات می‌کند، اما feature completeness یا GUI capture را خیر. | [LIVE VERIFIED] | نوع job و تفاوت runهای CI با GUI probe | برخی unit tests UI mapping/config/provider دارند؛ coverage کامل سنجیده نشده. |
| کلّ پروژه برای release مجوز روشن ندارد؛ Cargo metadata `UNLICENSED` گزارش شده است. | [LIVE VERIFIED] | Cargo manifests در SHA PR | تشخیص حقوقی نهایی نیست؛ مجوز و استفاده از artwork/نام‌های مرجع باید مالک تأیید کند. |
| مالک چهار capability و سیاست‌های read-only را خواسته است. | [OWNER CONFIRMED] | پیام‌های مالک در Task، 2026-12-25/26 | نیازمندی، قابلیت موجود یا آزمون‌شده ایجاد نمی‌کند. |
| مالک برای مأموریت جاری هفت سند، ساختار Drive و انتشار مستقل docs-only را مجاز کرده است. | [OWNER CONFIRMED] | Task Card کامل `/home/ubuntu/upload/pasted_content.txt`، بندهای ۱–۱۶ | merge، تغییر source/workflow، اجرای workflow و feature implementation در دامنه نیست. |
| GitHub API نشست `push=true` گزارش داد. | [LIVE VERIFIED] | `GET /repos/Mousapour-Lab/titan-control`; 2026-12-26 | اجازهٔ فنی است، نه مجوز عمومی تغییر؛ فقط هفت فایل سندی در branch جدید/PR مستقل. |
| Drive ریشه فقط سه Phase folder دارد و آرشیو جدید موجود نیست. | [LIVE VERIFIED] | Google Workspace CLI `drive files.list`, query parent `1Ylc43q-1R2aJt5RnXThXbpQi77a6AuO5`, 2026-12-26 | جست‌وجوی نام دقیق آرشیو، صفر نتیجه؛ این برچسب مربوط به زمان جست‌وجو است. |
| سه فایل قدیمی `PROJECT_LEDGER.md`, `PRODUCT_ROADMAP.md`, `EVIDENCE_AND_LIMITATIONS.md` قبلاً تحویل شده‌اند. | [UNKNOWN] | جست‌وجوی read-only قبلی در local/Drive/GitHub branches پیدا نکرد؛ Task file index گزارش‌ها را نشان می‌دهد نه این canonical files | عدم یافتن در scope مشخص، نبود مطلق در همهٔ accountها را ثابت نمی‌کند. این مجموعه از روی شواهد فعلی جدید تدوین می‌شود، نه بازسازی ادعایی نسخهٔ قدیمی. |
| `INC-001` باید open بماند و انتساب commit به مالک/Agent تعیین نشود. | [OWNER CONFIRMED] | Task Card دستور صریح دارد | تا دریافت و بررسی شواهد مستقیم مجوز تغییر نکند. |

## Claim Register دارای شناسه

در جدول قبلی همهٔ ادعاهای فنی اصلی فهرست شده‌اند؛ این register شناسه و فیلدهای audit موردنیاز Task Card را برای claimهای تصمیم‌ساز فراهم می‌کند. «گام بعدی» پیشنهاد راستی‌آزمایی است، نه مجوز اقدام.

### CLM-001 — وضعیت زندهٔ PR #3

- **Claim:** [LIVE VERIFIED] PR #3 در snapshot مشاهده open، non-draft، unmerged و mergeable بود؛ branch/head/base مشخص در `SOURCE_INDEX.md` ثبت شده است.
- **Source:** GitHub PR API و https://github.com/Mousapour-Lab/titan-control/pull/3؛ `updated_at=2026-12-26T12:52:30Z`.
- **Evidence type:** API state + branch refs.
- **Date:** ۲۰۲۶-۱۲-۲۶، حدود 19:21–19:33 Asia/Tehran.
- **Verification status:** LIVE VERIFIED.
- **Limitation:** وضعیت mutable است؛ mergeable به معنی permission/approval نیست.
- **Next verification:** پیش از هر انتشار docs branch، default branch و PR state را دوباره از API بخوان.

### CLM-002 — PR #1/#2 و تغییر فایل‌ها

- **Claim:** [LIVE VERIFIED] PR #1 (13 files) و PR #2 (2 files) merged؛ فایل‌ها و commitهای قابل مشاهده در PROJECT_HISTORY و SOURCE_INDEX فهرست شده‌اند.
- **Source:** `GET /pulls/1`, `/pulls/1/files`, `/pulls/1/commits`; همان endpoints برای #2؛ run-time dump `/home/ubuntu/terminal_full_output/2026-12-26_16-03-33_682795_413.txt`.
- **Evidence type:** GitHub pull/commit/files API.
- **Date:** merge: `2026-12-25T12:47:42Z` و `14:39:01Z`; مشاهده: `2026-12-26`.
- **Verification status:** LIVE VERIFIED.
- **Limitation:** commit trailer یا merge record مجوز انسانی، quality acceptance یا انتساب مالک را ثابت نمی‌کند.
- **Next verification:** اگر audit مالک خواست، مکالمهٔ authorization را همراه commit-level scope بررسی کند؛ `INC-001` مستقل باز بماند.

### CLM-003 — فایل‌های PR #3

- **Claim:** [LIVE VERIFIED] PR #3 چهار commit و سه changed files دارد؛ `main.slint` و دو workflow.
- **Source:** PR files/commits API، PR #3؛ `git diff --stat` روی clone detached.
- **Evidence type:** source-control diff.
- **Date:** ۲۰۲۶-۱۲-۲۶؛ HEAD `1cb3ffff...`.
- **Verification status:** LIVE VERIFIED.
- **Limitation:** آخرین commit فقط Workflow را تغییر می‌دهد؛ کل PR فقط Workflow نیست.
- **Next verification:** هر PR update آینده را جداگانه با base/head diff بررسی کن.

### CLM-004 — وضعیت صفحات و navigation

- **Claim:** [LIVE VERIFIED] ۱۱ route وجود دارد؛ Overview/Hardware data-driven، نه صفحه‌های دیگر؛ ۹ placeholder.
- **Source:** `apps/titan-desktop/src/state.rs` lines 1–122 و `apps/titan-desktop/ui/main.slint` lines 397–636 در SHA `1cb3ffff...`.
- **Evidence type:** source review + test source; Actions runs.
- **Date:** code snapshot `1cb3ffff...`; source review `2026-12-26`.
- **Verification status:** LIVE VERIFIED.
- **Limitation:** route unit test/compile به معنی visual integration یا feature implementation نیست.
- **Next verification:** برای هر صفحه acceptance و UI/data integration test جدا؛ screenshot test معتبر.

### CLM-005 — Theme state

- **Claim:** [LIVE VERIFIED] ظاهر static Vice City-inspired هست؛ Theme manager/selector/TOML persistence و Cyberpunk/R6S token sets دیده نشدند.
- **Source:** `main.slint`, `config.rs`, `main.rs` در SHA `1cb3ffff...`; config fields lines 8–74.
- **Evidence type:** source review.
- **Date:** ۲۰۲۶-۱۲-۲۶.
- **Verification status:** LIVE VERIFIED.
- **Limitation:** نتیجه مختص snapshot بررسی‌شده.
- **Next verification:** پس از مجوز feature، test برای selector, save/load, restart, fallback و ۳×۱۱ صفحه.

### CLM-006 — Windows provider و telemetry

- **Claim:** [LIVE VERIFIED] Windows API/WMI/NVML subset پیاده است؛ بعضی سنسورها Unsupported؛ مقدار واقعی تابع driver/hardware است.
- **Source:** `providers/windows.rs`, `telemetry.rs`, Cargo dependencies در SHA `1cb3ffff...`.
- **Evidence type:** source review و unit-test source/results در Windows CI.
- **Date:** code review `2026-12-26`؛ test runs `51950410517`/`51950415130`.
- **Verification status:** LIVE VERIFIED برای call path و suite success؛ UNKNOWN برای target hardware readings.
- **Limitation:** هیچ تست روی سیستم هدف انجام نشده.
- **Next verification:** ثبت model/driver/OS در target hardware و مقایسهٔ field-by-field با source OS/API.

### CLM-007 — Target hardware

- **Claim:** [OWNER CONFIRMED] هدف آزمایش مالک i5-13600K, RTX 4070 SUPER 12GB Gigabyte Gaming OC, Gigabyte Z790 (مدل دقیق/BIOS unknown), Corsair Vengeance 32GB DDR5-6000, Windows 11 است.
- **Source:** Task Card lines 113–121, `/home/ubuntu/upload/pasted_content.txt`.
- **Evidence type:** user-provided target profile.
- **Date:** Task Card version read `2026-12-26`.
- **Verification status:** OWNER CONFIRMED target only; not hardware verified.
- **Limitation:** Motherboard/BIOS exact model unknown; no direct machine inspection.
- **Next verification:** مالک مدل motherboard/BIOS را در زمان hardware test تأیید کند؛ فقط مجوز read-only.

### CLM-008 — Windows CI scope/results

- **Claim:** [LIVE VERIFIED] workflow format/check/test/Release build/artifact upload را دارد؛ در runهای `51950410517` و `51950415130` success؛ ۲۱ tests passed.
- **Source:** `.github/workflows/windows-ci.yml`, Actions jobs/logs at runs above.
- **Evidence type:** Workflow source + execution log.
- **Date:** runs started `2026-12-26T12:52:31Z`/`:34Z`; completed `13:02:41Z`/`13:01:48Z`.
- **Verification status:** LIVE VERIFIED for these runs.
- **Limitation:** اینها اجرای تاریخی‌اند؛ no GUI, network, vendor or target hardware proof.
- **Next verification:** در مستندات آینده test layers را جدا label کن؛ workflow مجدد فقط با مجوز.

### CLM-009 — Historical GUI run `51811143975`

- **Claim:** [LIVE VERIFIED] artifact دارای manifest, stderr و PNG واقعی Overview؛ job failure/exit 1؛ PNG بریده و Hardware capture ندارد.
- **Source:** Run https://github.com/Mousapour-Lab/titan-control/actions/runs/51811143975; artifact `17858658171`; local evidence paths در SOURCE_INDEX.
- **Evidence type:** GitHub run log, manifest, binary PNG inspection, app stderr.
- **Date:** run `2026-12-25T16:00:51Z`–`16:06:31Z`; manifest `16:06:11Z`.
- **Verification status:** LIVE VERIFIED.
- **Limitation:** manifest internal `overall_probe_passed=true`, app exit 0؛ shell final exit 1; native query exit code ثبت نشده.
- **Next verification:** run-specific trace/error isolation فقط در اجرای مجاز آینده؛ screenshot از Hardware جدا.

### CLM-010 — احتمالی بودن `$LASTEXITCODE`

- **Claim:** [UNKNOWN] انتقال status از `query user` یا process native توضیح قوی اما اثبات‌نشده برای exit 1 run قدیمی است.
- **Source:** Workflow snapshot at `e71bb6f...`; logs for run 518111; manifest run `51950410386` shows query exit 1 despite Active session.
- **Evidence type:** code-path comparison + later-run corroboration.
- **Date:** source history 2025-12-25/26; reviewed 2026-12-26.
- **Verification status:** UNKNOWN.
- **Limitation:** no query exit code captured in original manifest; final log alone does not identify culprit.
- **Next verification:** instrument each process exit/status in authorized code/workflow test; no blind rerun.

### CLM-011 — Current GUI run `51950410386`

- **Claim:** [LIVE VERIFIED] display 1024×768; request 1600×1000 returned −2; window 1256×819 outside display; nav/captures skipped; no PNG.
- **Source:** run https://github.com/Mousapour-Lab/titan-control/actions/runs/51950410386; artifact `17913665936`, `probe-manifest.json` SHA-256 `e7c96ca485c763ed573e6ca642632c580bb3317a82af3291537bcb58a7a38abb`.
- **Evidence type:** run API/log, downloaded JSON, stderr.
- **Date:** `2026-12-26T12:52:31Z`–`13:00:04Z`.
- **Verification status:** LIVE VERIFIED.
- **Limitation:** only one hosted-runner/session outcome; does not establish all runner modes.
- **Next verification:** enumerate actual modes/work area and capture only after geometry passes, with explicit owner permission.

### CLM-012 — Artifact screenshot identity/hash

- **Claim:** [LIVE VERIFIED] screenshot is true run-518111 PNG, dimensions 1256×819; SHA-256 `d6bf8581e1699fd9eba298acc43cc56f79d2bd6369d145cce5ecf1c10b875f64`.
- **Source:** local `/tmp/titan-doc-archive/evidence/run-51811143975/titan-windows-gui-probe/probe-window.png`; artifact ID `17858658171`.
- **Evidence type:** binary inspection + SHA-256 + visual review.
- **Date:** download/inspection `2026-12-26`.
- **Verification status:** LIVE VERIFIED.
- **Limitation:** image is clipped and shows Overview only; not accepted as complete screenshot.
- **Next verification:** real window capture after geometry check; separate Hardware PNG and manifest hashes.

### CLM-013 — Source architecture / missing features

- **Claim:** [LIVE VERIFIED] modular Rust/Slint app with Windows API/WMI/NVML; no DNS benchmark, recording/FFmpeg, SQLite history, Theme manager, PresentMon, NVAPI found in inspected tree.
- **Source:** commit-pinned code paths in SOURCE_INDEX; Cargo tree/manifests.
- **Evidence type:** repository tree/code search.
- **Date:** 2026-12-26 snapshot.
- **Verification status:** LIVE VERIFIED within audited files.
- **Limitation:** absence in reviewed snapshot only; no claim about future branches/commits.
- **Next verification:** if branch updates, rerun code review against new pinned SHA.

### CLM-014 — User safety requirements

- **Claim:** [OWNER CONFIRMED] DNS benchmark/GPU/BIOS read-only; no fake telemetry; no DNS/BIOS/firmware/voltage/overclock/fan-control write without separate permission.
- **Source:** Task Card lines 236–314 and preserved user messages.
- **Evidence type:** owner instruction.
- **Date:** 2026-12-25/26 conversation; Task Card read `2026-12-26`.
- **Verification status:** OWNER CONFIRMED.
- **Limitation:** user requirement, not implementation or test evidence.
- **Next verification:** future PR security review must verify read-only behavior in code and tests.

### CLM-015 — Performance targets and requirements

- **Claim:** [OWNER CONFIRMED] target idle RAM ~50MB or less, average CPU <0.5%, near-zero disk writes after settling; values are design targets, not measurements.
- **Source:** Task Card lines 318–350.
- **Evidence type:** owner-provided requirements.
- **Date:** Task Card read `2026-12-26`.
- **Verification status:** OWNER CONFIRMED target; measurement UNKNOWN.
- **Limitation:** no benchmark/perf run executed in this mission.
- **Next verification:** define device/idle scenario/time window and measure with repeatable profiler on Windows.

### CLM-016 — Existing GUI/CI artifacts

- **Claim:** [LIVE VERIFIED] current visible artifacts `17913371756`, `17912989556` are release executables with recorded size/hash; GitHub Releases list empty.
- **Source:** Actions API/artifact metadata and releases API.
- **Evidence type:** GitHub API metadata + CI log.
- **Date:** 2026-12-26.
- **Verification status:** LIVE VERIFIED at snapshot.
- **Limitation:** retention 7 days; artifact != published release.
- **Next verification:** before use, check artifact expiration/access and verify binary hash again; no release claim until release exists.

### CLM-017 — Prior documents recovery

- **Claim:** [UNKNOWN] canonical files requested earlier were not found in reported accessible local/Drive/checked GitHub trees; prior delivery not proven.
- **Source:** `/tmp/titan-doc-archive/research/source-evidence-notes.md` and task file-index search notes.
- **Evidence type:** bounded read-only search report.
- **Date:** 2026-12-26.
- **Verification status:** UNKNOWN beyond search scope.
- **Limitation:** no proof of global Drive/other Agent environment absence.
- **Next verification:** if owner supplies file URL/ID or transfer, compare actual content and provenance; do not reconstruct old file from memory.

### CLM-018 — Drive destination state

- **Claim:** [LIVE VERIFIED] parent `TITAN Control` listed Phase 01/02/03 folders; exact archive folder name search returned empty before creation.
- **Source:** Google Workspace CLI `drive.files.list`; parent ID `1Ylc43q-1R2aJt5RnXThXbpQi77a6AuO5`.
- **Evidence type:** Google Drive API list result.
- **Date:** 2026-12-26 19:29 Asia/Tehran.
- **Verification status:** LIVE VERIFIED at query time.
- **Limitation:** file list can change; archived docs not yet uploaded at this point.
- **Next verification:** after folder/file creation, fetch each by ID and validate parent/name/webViewLink.

### CLM-019 — Write access and publication scope

- **Claim:** [LIVE VERIFIED] GitHub API returned `permissions.push=true`; [OWNER CONFIRMED] current authorization is restricted to seven Markdown docs in new branch and standalone PR, no merge.
- **Source:** `GET /repos/Mousapour-Lab/titan-control`; Task Card lines 570–599.
- **Evidence type:** repository permissions API + owner instruction.
- **Date:** 2026-12-26 19:29 Asia/Tehran.
- **Verification status:** LIVE VERIFIED technical access; OWNER CONFIRMED scope.
- **Limitation:** permission could change; push access is not permission to modify other files.
- **Next verification:** immediately before branch/push, recheck default branch/head, branch name availability and `git diff --name-only`.

### CLM-020 — `INC-001` and attribution

- **Claim:** [OWNER CONFIRMED] `INC-001 — OPEN / UNRESOLVED` must remain open; no commit blame/permission conclusion.
- **Source:** Task Card lines 143–156 and 508–515.
- **Evidence type:** owner instruction.
- **Date:** Task Card read 2026-12-26.
- **Verification status:** OWNER CONFIRMED.
- **Limitation:** no direct audit closure authority in this task.
- **Next verification:** owner explicitly confirms closure decision and scope; until then keep issue open.

### CLM-021 — Drive archive and initial evidence set

- **Claim:** [LIVE VERIFIED] `TITAN_Control_Project_Archive` و ۹ زیرپوشه ساخته شدند؛ ۴۹ فایل نخست و سپس manifest آرشیو (مجموع ۵۰ فایل) از API با ID، نام، parent، لینک، اندازه و MD5 تأیید شدند.
- **Source:** Drive archive ID `1LHqxeBrKLaRtAeYtz8wBDe7uWzP-uUty`; folder map `/tmp/titan-doc-archive/drive-folder-map.json`; verification `/tmp/titan-doc-archive/drive-api-verification.ndjson`; manifest Drive ID `1b81hEzJaWnjkHUaKgoqH-Xf9wY_CRdF7`.
- **Evidence type:** Google Drive API create/list/get; local SHA-256 + remote MD5/size comparison for 49 initial files; direct GET verification for manifest.
- **Date:** ۲۰۲۶-۱۲-۲۶، 19:29–19:45 Asia/Tehran.
- **Verification status:** LIVE VERIFIED به‌عنوان snapshot زمان 19:29–19:45: آن زمان فقط ساختار و ۵۰ فایل اولیه ثبت شده بودند. تکمیل بعدی در CLM-024 مستند شده است.
- **Limitation:** Drive API checksum MD5 فقط برای تطبیق محتوا گزارش شده؛ checksumهای SHA-256 محلی در manifest قرار دارند. فایل‌های قبلی حفظ شده‌اند؛ هیچ‌کدام حذف یا overwrite نشده‌اند.
- **Next verification:** تکمیل آپلودها و ثبت metadata نسخه‌های نهایی در CLM-024 انجام شده است؛ مالک می‌تواند فایل‌ها را بازبینی کند.

### CLM-022 — انتشار مستندات در GitHub

- **Claim:** [LIVE VERIFIED] هفت فایل Markdown ابتدا در commit `2902c60b3a6a4c6b6b7df2b41bd335f181495fbd` روی branch `docs/titan-master-documentation-20261226` push و PR #4 ساخته شد. وضعیت نهایی PR زنده در Source Index ثبت شده؛ PR باز و ادغام‌نشده است و PR files API هفت مسیر مجاز را نشان می‌دهد.
- **Source:** commit https://github.com/Mousapour-Lab/titan-control/commit/2902c60b3a6a4c6b6b7df2b41bd335f181495fbd ; PR https://github.com/Mousapour-Lab/titan-control/pull/4 ; GitHub PR/files API.
- **Evidence type:** GitHub commit/PR/files API؛ Actions runs API.
- **Date:** commit `2026-12-26T16:24:40Z`; PR created `2026-12-26T16:24:43Z`.
- **Verification status:** LIVE VERIFIED؛ Actions API برای SHA commit هیچ runی نشان نداد.
- **Limitation:** `[skip ci]` workflowهای `push` و `pull_request` را طبق مستند رسمی GitHub skip می‌کند؛ هیچ test/CI/GUI Probe در نتیجهٔ این PR اجرا نشده، پس هیچ acceptance CI نسبت داده نمی‌شود.
- **Next verification:** مالک PR #4 را بازبینی کند؛ merge در مجوز این مأموریت نیست.

### CLM-023 — نسخه‌های اولیهٔ هفت سند در Drive

- **Claim:** [LIVE VERIFIED] هفت فایل `*_20261226_v1.md` در پوشه‌های مقرر آپلود و از Drive API با ID/name/parent/webViewLink/MIME/size/MD5 تأیید شدند.
- **Source:** آرشیو Drive https://drive.google.com/drive/folders/1LHqxeBrKLaRtAeYtz8wBDe7uWzP-uUty ; metadata `/tmp/titan-doc-archive/drive-final-docs-v1.json` ; فایل‌ها در `00_Project_Governance`, `01_Project_Ledger`, `02_Project_History`, `03_Product_Roadmap`, `04_Evidence`, `06_Decisions_Permissions`, `07_Issues_Risks`.
- **Evidence type:** Drive API `files.create` و `files.get`؛ تطبیق parent/name/link/size/MD5 و SHA-256 محلی.
- **Date:** ۲۰۲۶-۱۲-۲۶، حدود 19:55–19:56 Asia/Tehran.
- **Verification status:** LIVE VERIFIED برای هر هفت file ID و metadata ثبت‌شده.
- **Limitation:** این uploadها snapshot نسخهٔ نخست commit مستنداتی‌اند؛ فایل‌های قدیمی حفظ شده‌اند. نسخه‌های تکمیلی در CLM-024 با نام تازه ثبت شده‌اند و هیچ نسخه‌ای overwrite نشده است.
- **Next verification:** نسخه‌های تکمیلی نهایی و manifest checksum در CLM-024 با API تأیید شده‌اند؛ هر بازنگری بعدی باید نسخهٔ تازه و manifest متناظر بگیرد.


### CLM-024 — نسخه‌های نهایی و manifest تکمیلی Drive

- **Claim:** [LIVE VERIFIED] هفت سند نهایی در نسخه‌های نام‌گذاری‌شده، در پوشه‌های Task Card بارگذاری شدند؛ Drive API هر فایل را با ID، name، MIME، parent، webViewLink، size و MD5 تأیید کرد. اندازه و MD5 با بایت‌های محلی یکسان است؛ SHA-256 محلی هفت فایل در manifest تکمیلی آمده است. Manifest نیز جداگانه در Drive قرار گرفت و API تأیید شد.
- **Source:** آرشیو https://drive.google.com/drive/folders/1LHqxeBrKLaRtAeYtz8wBDe7uWzP-uUty ؛ manifest نهایی و لینک هر سند در `SOURCE_INDEX.md`؛ metadata محلی `/tmp/titan-doc-archive/drive-final-docs-v3.json`.
- **Evidence type:** Google Drive API `files.create` و `files.get` برای هفت سند و فایل manifest؛ محاسبهٔ SHA-256 محلی؛ تطبیق ID/name/parent/link/MIME/size/MD5.
- **Date:** ۲۰۲۶-۱۲-۲۶، حدود ۲۰:۰۰–۲۰:۰۵ Asia/Tehran.
- **Verification status:** LIVE VERIFIED برای هفت سند و manifest مکمل؛ نسخه‌های قبلی حفظ شدند و overwrite/delete انجام نشد.
- **Limitation:** Drive metadata، SHA-256 را ارائه نمی‌کند؛ manifest SHA-256 را از فایل‌های محلی ثبت می‌کند و MD5/size را با API مستقل تطبیق می‌دهد.
- **Next verification:** مالک در صورت نیاز فایل‌های نسخه‌دار را بازبینی کند؛ تغییرات بعدی باید نسخهٔ تازه و manifest متناظر بگیرند.

## محدودیت‌ها و خلأهای دانسته

1. [UNKNOWN] محیط hardware مالک، مدل دقیق GPU/driver، نسخهٔ BIOS/UEFI، Secure Boot و TPM در این مأموریت بررسی نشده‌اند.
2. [UNKNOWN] تمام ۹ صفحهٔ placeholder، میزان پیشرفت احتمالی در branchهای دیگر و وضعیت اجرا روی desktop واقعی به‌صورت runtime بازآزمایی نشده‌اند.
3. [UNKNOWN] برای DNS، benchmark جغرافیایی، success-rate سراسری یا endpointهای رسمی ارائه نشده؛ هیچ IP/رتبه‌بندی provider ساخته یا تأیید نشده است.
4. [UNKNOWN] برای Recording، codec licenses، ffmpeg binary packaging، capture backend، NVENC availability و playable output test بررسی اجرایی نشده‌اند.
5. [UNKNOWN] GUI screenshot از Hardware واقعی وجود ندارد. تنها PNG قدیمی Overview هم clipping دارد.
6. [UNKNOWN] علت دقیق exit code 1 در run قدیمی از log/manifest موجود ثابت نمی‌شود.
7. [UNKNOWN] داده‌های tool/agent/assistant از مکالمه ممکن است ناقص باشند؛ فقط ادعای فنی که در منبع حاضر قابل‌ردیابی باشد، واقعیت محسوب می‌شود.
8. [UNKNOWN] policy نهایی نسخه‌های Action/Node warning، مجوز پروژه و حق استفاده از artwork/نام‌ها به تصمیم مالک نیاز دارد.

## روش حفظ شواهد

در Drive فقط سندهای لازم و artifactهای بی‌خطرِ source log/manifest/PNG باید ذخیره شوند؛ secrets، access token، key یا config حساس نباید آپلود شود. برای هر artifact: run ID، artifact ID، زمان مشاهده، SHA-256، وضعیت expiry و محدودیت استفاده نوشته شود. فایل تاریخی موجود حذف/overwrite نمی‌شود.

## منابع

برای URL و path دقیق به [`SOURCE_INDEX.md`](SOURCE_INDEX.md)؛ برای chronology به [`PROJECT_HISTORY.md`](PROJECT_HISTORY.md) و برای ریسک‌ها به [`KNOWN_ISSUES_AND_RISKS.md`](KNOWN_ISSUES_AND_RISKS.md) رجوع کنید.
