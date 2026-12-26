# تاریخچهٔ پروژه — TITAN Control

**برش زمانی:** ۲۰۲۶-۱۲-۲۵ تا ۲۰۲۶-۱۲-۲۶ (Asia/Tehran)
**قاعدهٔ خواندن:** متن مکالمه نیاز/مجوز را نشان می‌دهد، نه لزوماً تحویل فنی. هر نتیجهٔ فنی باید با GitHub، سورس، artifact یا فایل مشخص تطبیق داده شود. تاریخ‌های دقیق UTC برای رویدادهای GitHub در جدول آمده‌اند؛ برای برخی پیام‌های مالک فقط روز/بازهٔ Task قابل اتکاست.

## خط زمانی

| تاریخ/زمان | رویداد | برچسب و شواهد | آنچه ثابت نمی‌شود |
|---|---|---|---|
| ۲۰۲۶-۱۲-۲۵، آغاز Task (بازهٔ 10:56Z به بعد) | [OWNER CONFIRMED] مالک از معماری ارائه‌شده در PDF پروژه گفت، بخش اول را خواست، سورس را فرستاد، Milestone 1 implementation و شروع/ادامهٔ کدنویسی را درخواست کرد و سپس خواست تغییرها در GitHub منتشر شوند. | متن کاربر در تاریخچهٔ همین Task؛ وضعیت GitHub بعدی نشان می‌دهد PRهای #1/#2 ادغام‌شده وجود دارند. | متن درخواست به‌تنهایی نمی‌گوید دقیقاً کدام commit به کدام دستور پاسخ داده یا آیا تمام Milestone 1 تحویل شده است. |
| ۲۰۲۶-۱۲-۲۵، 12:47:42Z | [LIVE VERIFIED] PR #1 در GitHub ادغام شد. | GitHub PR API؛ commit مربوطه و branch history در منبع زنده. | انتساب شخص/Agent، دامنهٔ دقیق مجوز یا رضایت نهایی نسبت به همهٔ فایل‌ها از زمان merge به‌تنهایی معلوم نیست. |
| ۲۰۲۶-۱۲-۲۵، پس از PR #1 | [OWNER CONFIRMED] مالک Milestone 2 را آغاز کرد و درخواست کرد حاصل کار به‌صورت PDF ارائه شود. [LIVE VERIFIED] در tree فعلی PR #3 فایل مستندات Milestone 2 وجود دارد، اما در این مأموریت محتوای PDF به‌عنوان specification یا acceptance بازتحلیل نشده است. | پیام مالک و فهرست فایل/درخت سورس. | وجود PDF به‌تنهایی تکمیل یا پذیرش همهٔ Milestone 2 را ثابت نمی‌کند. |
| ۲۰۲۶-۱۲-۲۵، 14:39:01Z | [LIVE VERIFIED] PR #2 در GitHub ادغام شد. | GitHub API؛ عنوان/فایل‌های PR در منبع. | محتوای محصول/مجوز فراتر از diff آن از تاریخ ادغام استنتاج نمی‌شود. |
| ۲۰۲۶-۱۲-۲۵، ادامهٔ بررسی PR #3 | [OWNER CONFIRMED] مالک مأموریت بررسی مستقل PR #3 و GUI Probe را داد و ابتدا صریحاً تغییر کد، Workflow، merge، push و اجرای دوباره را منع کرد؛ بعد خواست Screenshot واقعی با مرجع بصری مقایسه شود و معماری/مراحل Theme تدوین شود، همچنان بدون تغییر مخزن. | مکالمهٔ Task و گزارش‌های Phase قبلی به‌عنوان تاریخچه؛ سورس و artifact مستقل در ادامه بازبینی شدند. | ادعای Assistant مبنی بر اینکه علت failure قطعی است، بدون manifest/log مستقیم پذیرفته نمی‌شود. |
| ۲۰۲۶-۱۲-۲۵ تا ۲۶ | [OWNER CONFIRMED] مالک افزود DNS Discovery/Benchmark، Recording Studio، GPU Center و BIOS/Motherboard Center؛ برای DNS، GPU و BIOS محدودیت read-only تعیین کرد و تأکید کرد دادهٔ واقعی/unsupported از حدس جدا شود. | پیام مالک در Task؛ تطبیق فعلی با سورس در `EVIDENCE_AND_LIMITATIONS.md`. | درخواست قابلیت به معنی پیاده‌سازی یا مجوز تغییر سیستم کاربر نیست. |
| ۲۰۲۶-۱۲-۲۶، قبل از Phase 01 | [OWNER CONFIRMED] مالک اجرای آزمایشی را محدود به Workflow تأییدشده روی Windows runner، جمع‌آوری screenshot/manifest/log/ابعاد/exit code و آرشیو در Phase 01 کرد؛ commit, push, PR, merge و تغییر کد محصول را منع کرد. | پیام مالک؛ runها و فایل‌های واقعی GitHub جداگانه در این دفترکل. | مجوز workflow-only برای اجرا، به‌تنهایی مجوز commit/push نیست. |
| ۲۰۲۶-۱۲-۲۶، بعدتر | [OWNER CONFIRMED] مالک یک استثنای دقیق صادر کرد: commit/push Workflow به branch و به‌روزرسانی PR #3، سپس همان Workflow؛ پس از آن اجرای GUI Probe و Windows x64 CI ناشی از push را نیز مجاز کرد. | پیام‌های مالک در تاریخچهٔ Task؛ API نشان می‌دهد commit `1cb3ffff...` و runهای متناظر وجود دارند. | دامنهٔ این اجازه به محصول/سورس یا مجوزهای عمومی تغییرات تعمیم داده نمی‌شود. منشأ/انتساب مجوزی commit طبق Task Card جاری باز می‌ماند. |
| ۲۰۲۶-۱۲-۲۶، 12:52:14Z | [LIVE VERIFIED] commit چهارم PR #3 با SHA `1cb3ffff039e0a37b453bb32f346cfba839ee2d9` ثبت شد؛ آخرین commit فقط `.github/workflows/windows-screenshots.yml` را تغییر داد. | GitHub commit API / diff. | این حقیقت فنی به‌تنهایی وضعیت `INC-001` را حل نمی‌کند. |
| ۲۰۲۶-۱۲-۲۶، حدود 12:52Z–13:02Z | [LIVE VERIFIED] run `51950410386` (GUI Probe) failure شد؛ runهای Windows CI `51950410517` (push) و `51950415130` (pull_request) success شدند. هر دو CI log از ۲۱ تست موفق خبر می‌دهند. | GitHub Actions logs و artifacts؛ لینک‌ها در SOURCE_INDEX. | CI موفق، screenshot موفق، تکمیل UI، صحت telemetry روی سیستم مالک یا release را ثابت نمی‌کند. |
| ۲۰۲۶-۱۲-۲۶، 12:59:59Z تا 13:00Z | [LIVE VERIFIED] Artifact GUI run `51950410386` manifest/stderr دارد اما PNG ندارد؛ پنجرهٔ 1256×819 داخل desktop 1024×768 جا نمی‌شود، geometry fail و navigation/captures skip می‌شوند. | Artifact ID `17913665936`, manifest بررسی‌شده. | این run Screenshot معتبر Overview یا Hardware ارائه نمی‌دهد. |
| تاریخ run قدیمی، ۲۰۲۶-۱۲-۲۵T16:06:11Z | [LIVE VERIFIED] run `51811143975` یک PNG واقعی از Overview دارد، اما پنجره 1256×819 از 1024×768 بزرگ‌تر و بریده است؛ manifest موفقیت داخلی گزارش می‌کند، در حالی که shell step با exit 1 پایان یافته است. | Artifact ID `17858658171`, manifest/PNG/log بررسی‌شده. | علت PowerShell قطعی نیست؛ `query user`/`$LASTEXITCODE` فرضیهٔ قوی است، نه نتیجهٔ اثبات‌شده. Screenshot از Hardware وجود ندارد. |
| ۲۰۲۶-۱۲-۲۶، بعد از Probe | [OWNER CONFIRMED] مالک Phase 02 را صرفاً برای مقایسهٔ راهکارهای resolution و Phase 03 را برای ارزیابی نهایی runner/امنیت/پذیرش خواست؛ هر دو مرحله اجرای Workflow، تغییر Git/کد، نصب Runner و merge را منع می‌کردند و برایشان پوشه‌های Drive مشخص درخواست شد. [HISTORICAL EVIDENCE] گزارش Phase 02 به self-hosted/VM کنترل‌پذیر به‌عنوان گزینهٔ قوی‌تر متمایل بود؛ گزارش نهایی Phase 03 رویکرد GitHub-hosted با کشف و انتخاب mode واقعی را اولویت داد و isolated VM را فقط fallback در صورت شکست hosted گذاشت. این تغییر توصیه حفظ می‌شود، نه اینکه یکی از آن‌ها به‌عنوان آزمایش‌شده معرفی شود. | مکالمهٔ مالک و گزارش‌های `Phase02_Runner_Resolution_Strategy_FA_20261226.md`, `Phase03_Final_Runner_Strategy_Validation_FA_20261226.md` و `Phase03_Complete_Combined_Runner_Strategy_FA_20261226.md` در آرشیو/manifest Drive. | گزارش Phase دربارهٔ امکان‌پذیری و ترجیح راهبرد است؛ هیچ mode یا runner در این مراحل نصب/راه‌اندازی/آزمایش نشد. |
| ۲۰۲۶-۱۲-۲۶، بعدتر | [OWNER CONFIRMED] مالک اسناد Phase 03 را خواست ادغام شوند. سپس درخواست بازیابی read-only سه سند canonical از خروجی قبلی داد و QA را تا دریافت آن‌ها متوقف کرد؛ گزارش جست‌وجو بیان کرد اسناد در مسیرهای قابل دسترسی/Drive/شاخه‌های بررسی‌شده پیدا نشده‌اند. | گزارش جست‌وجوی تاریخچهٔ Task و notes؛ این «عدم‌یافتن در محدودهٔ جست‌وجو» است، نه اثبات نبود در کل حساب. | وجود قبلی سه سند یا اینکه Agent دیگری آن‌ها را ساخته باشد اثبات نشد. ادعای تحویل قبلی معتبر تلقی نمی‌شود. |
| ۲۰۲۶-۱۲-۲۶، درخواست جاری | [OWNER CONFIRMED] مالک گفت Task Card را مو به مو اجرا کن. این مأموریت اکنون صریحاً ساخت هفت Markdown، QA، ساخت آرشیو امن Drive و انتشار docs-only مستقل GitHub را در صورت destination و write access روشن اجازه می‌دهد. | Task Card `/home/ubuntu/upload/pasted_content.txt` و دستور مالک جاری. | این مجوز شامل تغییر Source/Workflow، اجرای CI یا Probe، merge یا انتشار خارج از `docs/project-governance/` نیست. |
| ۲۰۲۶-۱۲-۲۶، 19:29 Asia/Tehran | [LIVE VERIFIED] مقصد Drive بررسی شد؛ آرشیو `TITAN_Control_Project_Archive` موجود نبود، سه Phase folder موجود بودند. GitHub API نشان داد `push=true`, `main` زنده `0011fc...`, protection=false. | gws Drive list و GitHub API. | این مرحله هنوز به‌تنهایی فایل Drive، branch، commit یا PR مستنداتی ایجاد نکرده است. |
| ۲۰۲۶-۱۲-۲۶، حدود 19:29–19:45 Asia/Tehran | [LIVE VERIFIED] آرشیو Drive با نام `TITAN_Control_Project_Archive` زیر ریشهٔ پروژه ساخته شد؛ هر ۹ زیرپوشهٔ Task Card از API فهرست‌خوانی شدند. ۴۹ فایل نخست و سپس `DRIVE_ARCHIVE_MANIFEST_20261226.json` (مجموعاً ۵۰ فایل) با name/ID/parent/webViewLink/size/MD5 از API تأیید شدند. | Google Drive API list/get؛ archive folder ID `1LHqxeBrKLaRtAeYtz8wBDe7uWzP-uUty`; manifest ID `1b81hEzJaWnjkHUaKgoqH-Xf9wY_CRdF7`. | این ردیف snapshot همان ساعت است: نسخه‌های نهایی هنوز بارگذاری نشده بودند. رویدادهای تکمیلی آرشیو و انتشار در ردیف‌های بعد ثبت شده‌اند. Manifest نخست SHA-256 محلی و MD5های Drive را نگه می‌دارد. |
| ۲۰۲۶-۱۲-۲۶T16:24:40Z تا 16:24:52Z | [LIVE VERIFIED] هفت Markdown در commit `2902c60b3a6a4c6b6b7df2b41bd335f181495fbd` روی branch مستقل `docs/titan-master-documentation-20261226` push و PR مستقل #4 در `https://github.com/Mousapour-Lab/titan-control/pull/4` ساخته شد؛ PR باز و ادغام‌نشده است. پیام commit شامل `[skip ci]` بود؛ API پس از push هیچ Actions runی برای SHA آن نیافت. | GitHub commit/PR API، `PR files` API و Actions runs API؛ `main` base `0011fc76670c8da8fa417dab4bfa1120adf2e8da`. | این انتشار فقط ۷ Markdown در `docs/project-governance/` است؛ PR #3 و `main` تغییر نکردند؛ هیچ Workflow یا تستی اجرا نشد. |
| ۲۰۲۶-۱۲-۲۶، حدود 19:55–19:56 Asia/Tehran | [LIVE VERIFIED] هفت نسخهٔ نام‌گذاری‌شدهٔ `*_20261226_v1.md` در زیرپوشه‌های مربوط آرشیو Drive آپلود شدند؛ برای هرکدام API metadata شامل ID/name/parent/webViewLink/size/MD5 بازیابی و تطبیق شد. | Google Workspace CLI/Drive API، فایل metadata `/tmp/titan-doc-archive/drive-final-docs-v1.json`; archive folder `1LHqxeBrKLaRtAeYtz8wBDe7uWzP-uUty`. | این نسخه‌ها وضعیت محتوای commit نخست را ثبت می‌کنند. فایل‌های قدیمی حفظ شدند؛ برای سندی overwrite یا delete انجام نشد. |

| ۲۰۲۶-۱۲-۲۶، حدود 19:57–20:01 Asia/Tehran | [LIVE VERIFIED] چهار commit docs-only پس از انتشار اولیه تا آن زمان انجام شده بود: commit `1afe28724da034ce877f364bd04f625c1a0325d2` برای پنج سند، سپس `e7893865d6e686a6975fc685296fb81bf819240a`، `08c0899719dc7953b89d76984b87e811c0b69b0b` و `51ac7d23713460d8a70ca93ca4ab7f3df955eb6f` برای Source Index. commitها `[skip ci]` داشتند و Actions API برای هر SHA صفر run نشان داد. | GitHub commit, PR و Actions APIs؛ branch `docs/titan-master-documentation-20261226`. | هیچ CI/Workflow اجرا نشد؛ PR #4 باز و unmerged ماند؛ SourceIndex live لینک‌های نسخه‌های نهایی Drive دارد. |

## کارهایی که در تاریخچه موجودند اما نتیجهٔ آن‌ها محدود است

- [HISTORICAL EVIDENCE] گزارش‌های Phase 01/02/03 در فهرست Task artifacts دیده می‌شوند. آن‌ها گزارش/طرح‌اند و نباید به‌جای وضعیت زندهٔ GitHub یا product capability استفاده شوند.
- [LIVE VERIFIED] در سورس PR، `VERIFICATION.md`, `ARCHITECTURE.md`, `HARDWARE_SUPPORT.md`, `RESOURCE_BUDGET.md`, ADRها و PDF Milestone 2 وجود دارند. این مأموریت بدون بازخوانی تمام متن آن‌ها، ادعای پذیرش/تکمیلشان را مطرح نمی‌کند.
- [AGENT CLAIM] هر گزارش قدیمی که می‌گوید فایل canonical در Drive یا GitHub تحویل شده، باید با ID/URL زنده تأیید شود. در جست‌وجوهای گزارش‌شدهٔ پیشین سه فایل canonical پیدا نشدند و هیچ سندی را صرفاً از حافظه بازسازی‌شده به‌عنوان «نسخهٔ قبلاً تحویل‌شده» معرفی نمی‌کنیم.

## Census تغییرات GitHub

### PR #1 — foundation/telemetry/CI

- [LIVE VERIFIED] PR #1 با عنوان `Arena/3802772c titan control` از `arena/3802772c-titan-control` به `main` ادغام شد `2026-12-25T12:47:42Z`; head `9fe1d5b6d44420f8088f6176958fde3ee5213319`, base `e92aa2aefc4726cd01b6f38d5062c125a24cc1cb`.
- [LIVE VERIFIED] فایل‌های تغییرکرده (۱۳): `.github/workflows/windows-ci.yml` (افزودن 166 line); `README.md` (+38/−20); `apps/titan-desktop/src/main.rs` (+323/−69); `scheduler.rs` (+271/−23); `telemetry.rs` (+51); `ui/main.slint` (+104); `docs/ADR/0001-foundation-stack-and-licensing.md` (+27/−12); `docs/ADR/0002-stop-before-hardware-telemetry.md` (+10/−4); `docs/ADR/0003-telemetry-provider-architecture.md` (+53, add); `docs/ARCHITECTURE.md` (+43/−19); `docs/HARDWARE_SUPPORT.md` (+61/−25); `docs/RESOURCE_BUDGET.md` (+125/−14); `docs/VERIFICATION.md` (+221, add).
- [LIVE VERIFIED] commit sequence, date/time UTC, message gist: `9feb11ef3d8b6a60e3a959c18bb777854a731e68` (11:58:38, stabilize telemetry/hardware center); `f959e0fbb752f1067a7b8d48af8f2570182acd02` (11:58:44, add Windows CI); `c6589515fda2390b1d2db4c01ae466ce8f17a8d9` (12:00:35, formatter diagnostics); `1c7fb51e2865d5f095d097b7e6a945f501d90379` (12:01:30, timer formatting/CI); `0bd07f34b995c1b692378b6bfe1a233d832a8a02` (12:02:38, Windows diagnostics); `ac20545a8a9ce48af7bea8044a331f56549e8757` (12:04:25, MSVC shell diagnostics); `14baf9da3ce97139aab08c4b670f62b918abeea9` (12:22:23, compact diagnostics); `9fe1d5b6d44420f8088f6176958fde3ee5213319` (12:47:24, format Rust/improve CI diagnostics).
- [LIVE VERIFIED] commit messages in this PR include a `Co-authored-by: arena-ai-coding-agent[bot]` trailer. This is commit metadata only; it does not identify a human, establish a user's permission or determine accountability.

### PR #2 — restore Windows x64 CI

- [LIVE VERIFIED] PR #2 `fix: restore Windows x64 CI build` از `arena/85f915c8-titan-control`, head `8ab7fe6be506ad18ee408885b45ba05521f06fc2`, base `5c5beb97e23c174a9cec23dabd843852faf06aa3`, در `2026-12-25T14:39:01Z` ادغام شد.
- [LIVE VERIFIED] فقط دو فایل تغییر کردند: `.github/workflows/windows-ci.yml` (+13) و `apps/titan-desktop/src/main.rs` (+3/−2).
- [LIVE VERIFIED] دو commit: `07b8b895c6e7b4033bba2256263bebd53d340417` (`2026-12-25T13:54:22Z`, correct memory reading option types) و `8ab7fe6be506ad18ee408885b45ba05521f06fc2` (`14:06:49Z`, emit Windows test summaries). Commit messages نیز Co-authored-by bot trailer دارند؛ این metadata مجوز/عامل انسانی را اثبات نمی‌کند.

### PR #3 — visual system, artifacts, GUI Probe

- [LIVE VERIFIED] PR #3 با عنوان `Phase 1: shared Vice City-inspired visual system`, branch `arena/ec306f22-titan-control`, در snapshot 2026-12-26 باز/non-draft/unmerged بود؛ base `0011fc76670c8da8fa417dab4bfa1120adf2e8da`; head `1cb3ffff039e0a37b453bb32f346cfba839ee2d9`.
- [LIVE VERIFIED] سه فایل تغییر کل PR: `.github/workflows/windows-ci.yml` (+28); `.github/workflows/windows-screenshots.yml` (+637); `apps/titan-desktop/ui/main.slint` (+431/−148). چهار commit: `39db8232a664b3d95f6afdd2b03c56d0a8868cf8` (2026-12-25T15:00:02Z, shared visual system); `1b55368e5846a3cd97d6ceaca814435426677929` (15:20:02Z, release executable artifact); `e71bb6f38391cf2bf85f490d645d760723b724a0` (16:00:48Z, isolated GUI feasibility probe); `1cb3ffff039e0a37b453bb32f346cfba839ee2d9` (2026-12-26T12:52:14Z, improve GUI probe capture).
- [LIVE VERIFIED] commit `39db823...` body explicitly states shared static design tokens/components were applied to navigation, Overview, Hardware and nine placeholder pages; no telemetry/control values were added. This is commit-message text, corroborated by source review, but not proof of three dynamic themes.
- [UNKNOWN] `INC-001 — OPEN / UNRESOLVED`: although the current event sequence includes earlier no-change instructions and later narrowly scoped authorization, the Task Card requires the commit permission attribution to remain unresolved.

## فهرست runهای Windows در branch PR #3

| Run ID | Event/commit | نتیجهٔ GitHub | تفسیر محدود |
|---|---|---|---|
| `51803579259` | push, `39db823...` (commit اول PR #3) | [LIVE VERIFIED] success | Windows x64 CI؛ run تاریخی |
| `51803598387` | pull_request, `39db823...` (commit اول PR #3) | [LIVE VERIFIED] success | Windows x64 CI؛ run تاریخی |
| `51806125807` | push, `1b55368...` | [LIVE VERIFIED] success | Windows x64 CI؛ artifact upload change |
| `51806131788` | pull_request, `1b55368...` | [LIVE VERIFIED] success | Windows x64 CI |
| `51811143898` | push, `e71bb6f...` | [LIVE VERIFIED] success | Windows x64 CI؛ جدا از GUI Probe |
| `51811151193` | pull_request, `e71bb6f...` | [LIVE VERIFIED] success | Windows x64 CI؛ جدا از GUI Probe |
| `51811143975` | push, `e71bb6f...` | [LIVE VERIFIED] failure | GUI Probe؛ واقعی اما بریدهٔ Overview؛ علت exit 1 نامعلوم |
| `51950410517` | push, `1cb3ffff...` | [LIVE VERIFIED] success | ۲۱ Rust tests passed؛ Release build/artifact |
| `51950415130` | pull_request, `1cb3ffff...` | [LIVE VERIFIED] success | ۲۱ Rust tests passed؛ Release build/artifact |
| `51950410386` | push, `1cb3ffff...` | [LIVE VERIFIED] failure | GUI Probe؛ geometry fail، هیچ PNG |

این فهرست برای branch/commitهای قابل‌مشاهده در Actions API است؛ آن را فهرست کامل همهٔ project workflows یا تمام branches تاریخچه تلقی نکن.

## منابع تاریخچه

- [SOURCE_INDEX.md](SOURCE_INDEX.md): commitها، PRها، runها، artifactها و مسیرهای محلی.
- [EVIDENCE_AND_LIMITATIONS.md](EVIDENCE_AND_LIMITATIONS.md): جدول ادعا/شاهد/حد اعتبار، از جمله هر دو GUI run.
- [DECISIONS_AND_PERMISSIONS.md](DECISIONS_AND_PERMISSIONS.md): ثبت جزئی دامنهٔ مجوزها و موارد ممنوع.
