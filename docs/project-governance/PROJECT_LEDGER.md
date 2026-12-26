# دفترکل پروژه — TITAN Control

**نسخه:** 1.0
**تاریخ وضعیت:** ۲۰۲۶-۱۲-۲۶ (Asia/Tehran)
**دامنه:** وضعیت زندهٔ GitHub و سورس PR #3 در SHA `1cb3ffff039e0a37b453bb32f346cfba839ee2d9`، نتایج زندهٔ دو Windows CI و دو GUI Probe، و تاریخچهٔ مجوزهای مالک در Task جاری.
**وضعیت انتشار:** [LIVE VERIFIED] بستهٔ هفت سند در branch مستقل `docs/titan-master-documentation-20261226` و PR #4 باز و ادغام‌نشده است؛ نسخه‌های Drive و manifest تکمیلی نهایی با API تأیید شده‌اند. SHA/URLهای جاری در `SOURCE_INDEX.md` هستند.

## راهنمای برچسب‌ها

ادعاهای فنی/تاریخی مهم در این مجموعه یکی از این برچسب‌ها را دارند: `[LIVE VERIFIED]` مشاهدهٔ مستقیم و زمان‌دار GitHub، فایل، کد یا artifact؛ `[OWNER CONFIRMED]` نیاز یا مجوزی که مالک در مکالمه ثبت کرده است؛ `[HISTORICAL EVIDENCE]` گزارش یا artifact تاریخی که وضعیت امروز را به‌تنهایی اثبات نمی‌کند؛ `[AGENT CLAIM]` گفتهٔ Agent که مستقلاً تأیید نشده است؛ `[ASSISTANT RECOMMENDATION]` پیشنهاد آینده، نه قابلیت موجود؛ `[UNKNOWN]` دادهٔ ناکافی برای نتیجه‌گیری.

## خلاصهٔ مدیریتی

- [LIVE VERIFIED] مخزن Rust 2024 با رابط Slint 1.19.1، ساختار workspace و معماری modular monolith دارد. PR #3 روی branch `arena/ec306f22-titan-control` در `1cb3ffff...` باز، غیر Draft و ادغام‌نشده است؛ base زندهٔ `main` برابر `0011fc76670c8da8fa417dab4bfa1120adf2e8da` است. PR سه فایل را تغییر می‌دهد: دو Workflow ویندوز و `main.slint`.
- [LIVE VERIFIED] ۱۱ شناسه/صفحه در ناوبری تعریف شده است. فقط Overview و Hardware رابط داده‌محور دارند؛ نه تست بصری/تعامل UI کامل، نه تأیید سخت‌افزار مالک ثبت شده است. ۹ صفحهٔ دیگر placeholder هستند.
- [LIVE VERIFIED] ظاهر ثابت Vice City-inspired در UI وجود دارد؛ Theme Manager، انتخاب Theme از Settings و ذخیره Theme در TOML وجود ندارد. Cyberpunk و Rainbow Six Siege Tactical پیاده‌سازی نشده‌اند.
- [LIVE VERIFIED] Windows CI در runهای `51950410517` و `51950415130` روی HEAD PR موفق بوده است؛ هر دو log مربوطه ۲۱ تست عبورکرده را نشان می‌دهند. این‌ها اجراهای زندهٔ تاریخی نسبت به همین دفترکل‌اند، نه تست‌هایی که این مأموریت دوباره اجرا کرده باشد.
- [LIVE VERIFIED] GUI Probe قابل‌قبول نیست: run `51950410386` با علت مستقیم geometry نامعتبر، ناوبری و capture را skip کرد؛ PNG تولید نشد. run قدیمی `51811143975` PNG واقعی Overview داشت، ولی پنجره از نمایشگر بزرگ‌تر و تصویر بریده بود و خود Workflow failure شد. علت دقیق exit code قدیمی اثبات نشده است.
- [OWNER CONFIRMED] DNS Benchmark باید Read-only باشد؛ GPU Center و BIOS/Motherboard Center نیز فقط اطلاعات قابل‌خواندن را نمایش دهند. تغییر DNS سیستم، BIOS/Firmware، ولتاژ، فرکانس، Overclock و کنترل فن ممنوع است مگر مجوز و طراحی جداگانه.
- [UNKNOWN] انتساب مجوزی commit نهایی Workflow در PR #3 عمداً حل‌نشده است: `INC-001 — OPEN / UNRESOLVED`. وجود commit یا نتیجهٔ mergeability به‌تنهایی مجوز مالک را اثبات نمی‌کند.

## معماری و مرز اثبات

- [LIVE VERIFIED] Workspace برنامه در `apps/titan-desktop` است؛ رابط در `apps/titan-desktop/ui/main.slint` و کد Rust در `apps/titan-desktop/src/` قرار دارد. فایل‌های مشاهده‌شده شامل `main.rs`, `config.rs`, `provider.rs`, `providers/windows.rs`, `scheduler.rs`, `state.rs`, `telemetry.rs` هستند.
- [LIVE VERIFIED] Windows provider از `GetSystemTimes`, `GlobalMemoryStatusEx`, `GetPerformanceInfo`, `GetProcessMemoryInfo`, WMI و `nvml-wrapper` بهره می‌گیرد. CPU utilization، بعضی مقادیر حافظه، مدل/شناسهٔ GPU، GPU utilization/حافظه/دمای هسته و هویت مادربرد/BIOS از مسیرهای مشخص خوانده می‌شوند؛ در دسترس بودن آن‌ها وابسته به Windows، driver و سخت‌افزار است.
- [LIVE VERIFIED] مدل Telemetry تفاوت `Valid`, `Stale`, `Unsupported`, `Unavailable`, `Error` را نگه می‌دارد؛ عدد صفر نباید جای دادهٔ ناموجود/Unsupported را بگیرد.
- [LIVE VERIFIED] `AppConfig` فعلی فقط `language`, `start_minimized`, `launch_at_startup` را در TOML ذخیره می‌کند. هیچ Theme field وجود ندارد.
- [UNKNOWN] عملکرد محصول روی سیستم مالک، پوشش همهٔ سازندگان GPU، صحت هر سنسور روی hardware واقعی و نرخ/دقت اندازه‌گیری در target machine در این مأموریت مستقلاً ارزیابی نشده است.

## وضعیت ۱۱ صفحه

| صفحه | وضعیت کد/رابط | داده و محدودیت کنونی | تست/اثبات | مرحلهٔ بعدی پیشنهادی |
|---|---|---|---|---|
| Overview | [LIVE VERIFIED] `Implemented`; کارت‌های خلاصه و نمودار/خوانش از snapshot | داده از sampler/provider؛ دادهٔ ساختگی نباید real معرفی شود | [LIVE VERIFIED] workspace CI سبز؛ تست بصری صفحه ثبت نشده؛ سخت‌افزار مالک تأیید نشده | Probe واقعی با navigation و screenshot کامل |
| Hardware | [LIVE VERIFIED] `Implemented`; بخش‌های CPU/GPU/Board/BIOS/Storage | فقط فیلدهای در دسترس provider؛ برخی Unsupported؛ کارت ممکن است اطلاعات بیشتری از provider نمایش دهد | [LIVE VERIFIED] CI workspace؛ بدون capture واقعی Hardware یا تست hardware مالک | Probe و تست Windows/NVML/WMI با وضعیت Unsupported دقیق |
| Gaming | [LIVE VERIFIED] `Planned`; placeholder | تشخیص بازی/جلسهٔ gaming اثبات نشده | state navigation test فقط | تعریف telemetry و acceptance جداگانه |
| Performance | [LIVE VERIFIED] `Planned`; placeholder | نمودار/بنچمارک عملکرد صفحه کامل نیست | state navigation test فقط | تعریف collection/history و هزینهٔ نمونه‌برداری |
| Cooling & GPU | [LIVE VERIFIED] `Planned`; placeholder | GPU پایه در provider هست؛ کنترل فن/ولتاژ/فرکانس وجود ندارد و ممنوع است | workspace CI؛ سخت‌افزار واقعی تست نشده | نمایش Read-only قابلیت‌های واقعاً در دسترس NVML |
| Network | [LIVE VERIFIED] `Planned`; placeholder | DNS Discovery/Benchmark/رتبه‌بندی پیاده‌سازی نشده | هیچ network benchmark در CI یا محصول اثبات نشده | endpointهای رسمی، اندازه‌گیری کنترل‌شده و بدون تغییر DNS سیستم |
| Overlay | [LIVE VERIFIED] `Planned`; placeholder | overlay فعال/قابل‌سنجش در سورس اثبات نشده | navigation test فقط | بررسی محدودیت OS/گرافیک و طراحی بعد از اثبات |
| Recording | [LIVE VERIFIED] `Planned`; placeholder | ضبط ویدئوی واقعی، FFmpeg/NVENC، pause/resume یا بازیابی فایل وجود ندارد | هیچ فایل ویدیویی خروجی یا playback test ثبت نشده | PoC واقعی با خروجی قابل پخش و مجوز FFmpeg |
| System | [LIVE VERIFIED] `Planned`; placeholder | داده‌های system موجود محدود به providerهای مشاهده‌شده است | workspace CI؛ system integration کامل نیست | scope read-only و status-aware |
| History | [LIVE VERIFIED] `Planned`; placeholder | ذخیرهٔ تاریخچهٔ نمونه‌برداری/SQLite اثبات نشده | هیچ DB/history integration ثبت نشده | تصمیم retention/privacy/storage قبل از پیاده‌سازی |
| Settings | [LIVE VERIFIED] `Planned` به‌عنوان پنل تنظیمات؛ config پایه جداگانه `Implemented` | TOML فقط language/start-minimized/launch-at-startup؛ انتخاب Theme وجود ندارد | `config.rs` unit tests در CI (گردش تنظیمات/حالت پیش‌فرض/زبان خالی)؛ UI Settings تست نشده | Theme selector و persistence پس از Theme Manager |

**حدّ ادعا:** [LIVE VERIFIED] `state.rs` همهٔ ۱۱ عنوان/شناسه را در navigation مدل می‌کند و تست‌های نگاشت/شناسه/ناوبری دارد؛ این به معنی پیاده‌سازی قابلیت‌های هر صفحه نیست.

## Themeها

| Theme | palette/style درخواستی مالک | وضعیت زنده در سورس | انتخاب/پایداری/پوشش |
|---|---|---|---|
| Vice City | [OWNER CONFIRMED] Black / Deep Purple؛ Neon Pink؛ Cyan؛ Glassmorphism؛ Controlled glow؛ Cinematic appearance. | [LIVE VERIFIED] رابط فعلی ظاهر ثابت Vice City-inspired دارد؛ این مشاهده به‌معنی وجود Theme Manager یا اثبات تطابق کامل با همهٔ خواسته‌های palette نیست. | [LIVE VERIFIED] انتخاب از Settings، ذخیره در TOML و بازیابی پس از Restart دیده نشد؛ پوشش پویا و آزمون ۱۱ صفحه وجود ندارد. |
| Cyberpunk | [OWNER CONFIRMED] Dark charcoal / black؛ Magenta؛ Electric cyan؛ Limited purple؛ Industrial futuristic style؛ High contrast. | [LIVE VERIFIED] token set یا پیاده‌سازی قابل انتخابی در snapshot بررسی‌شده دیده نشد. | انتخاب، TOML، restart persistence و پوشش ۱۱ صفحه وجود ندارد؛ وضعیت درخواستی `Not Started`. |
| Rainbow Six Siege Tactical | [OWNER CONFIRMED] Graphite / charcoal؛ Muted tactical yellow؛ Neutral white and grey؛ Professional minimal design؛ No neon effects. | [LIVE VERIFIED] token set یا پیاده‌سازی قابل انتخابی در snapshot بررسی‌شده دیده نشد. | انتخاب، TOML، restart persistence و پوشش ۱۱ صفحه وجود ندارد؛ وضعیت درخواستی `Not Started`. |

**مرز شواهد:** [LIVE VERIFIED] هیچ مجموعهٔ کد رنگ hex مستقلی به‌عنوان specification مالک در Task Card تعیین نشده است؛ این Ledger عمداً hex تازه‌ای اختراع نمی‌کند. نام‌های بازی فقط برچسب/مرجع سبک‌اند و از لوگو، شخصیت یا artwork اختصاصی استفاده نشود.

## وضعیت قابلیت‌های اصلی

| قابلیت | اکنون وجود دارد | باید ساخته/اثبات شود | مرز ایمنی/سنجش |
|---|---|---|---|
| DNS Discovery & Benchmark | [LIVE VERIFIED] هیچ صفحه یا resolver benchmark در سورس فعلی دیده نشد | فهرست providerهای مستند با IP رسمی، health/latency/resolution metrics و انتخاب endpoints | [OWNER CONFIRMED] DNS سیستم هرگز تغییر نکند؛ شبکه و نتایج تابع موقعیت/ISP/زمان‌اند |
| Recording Studio | [LIVE VERIFIED] صفحه placeholder؛ ضبط واقعی/FFmpeg/NVENC وجود ندارد | capture صفحه/پنجره/مانیتور، pause/resume، encoder status، فایل واقعی و playback validation | [OWNER CONFIRMED] ضبط باید واقعی باشد؛ [UNKNOWN] licensing/build/runtime dependencies هنوز حل نشده |
| GPU Center | [LIVE VERIFIED] telemetry پایه از NVML: model, utilization, memory, core temperature در صورت دسترسی | driver/BIOS, clocks, power, fan/encoder capabilities فقط از API رسمی و در صورت پشتیبانی | [OWNER CONFIRMED] Read-only؛ voltage/frequency/overclock/fan control ممنوع |
| BIOS & Motherboard Center | [LIVE VERIFIED] WMI هویت `Win32_BaseBoard`, `Win32_BIOS`, اطلاعات storage | UEFI/Secure Boot/TPM، memory speed/capacity، فیلدهای دقیق و Unsupported state | [OWNER CONFIRMED] Read-only؛ هیچ firmware/boot/BIOS change مجاز نیست |

## GUI Probe و CI

- [LIVE VERIFIED] `51811143975`: Workflow failure با log پایانی `Process completed with exit code 1`; artifact شامل `probe-manifest.json`, `app-stderr.log`, PNG واقعی Overview. Manifest: app exit `0`, `overall_probe_passed=true`, display `1024×768`, window `1256×819` در `(130,130)`. PNG `1256×819`, SHA-256 `d6bf8581e1699fd9eba298acc43cc56f79d2bd6369d145cce5ecf1c10b875f64`; پنجره بریده است، Hardware ثبت نشده.
- [LIVE VERIFIED] `51950410386`: display `1024×768`; درخواست mode `1600×1000` با `-2` رد شد؛ window `1256×819` در `(104,104)` جا نمی‌شود؛ launch/window/exit 0 موفق؛ geometry fail و هر دو navigation/capture skip؛ screenshot موجود نیست. `query_user_exit_code=1` با وجود متن active session و `user_interactive=true`.
- [UNKNOWN] stale PowerShell `$LASTEXITCODE` ناشی از اجرای `query user` توضیح محتمل exit 1 در run قدیمی است، اما آن run exit code فرمان را در manifest نگرفته و log علت داخلی را مشخص نمی‌کند. این نتیجه «علت قطعی» نیست.
- [LIVE VERIFIED] Windows CI `51950410517` و `51950415130` موفق؛ workflow شامل format, check, test, Release build و artifact upload است. run push صریحاً `21 passed; 0 failed` گزارش می‌کند؛ run PR نیز موفق و شامل ۲۱ تست است. آزمون GUI/hardware در این Windows CI ادعا نمی‌شود.

## Git، PR و Milestoneها

- [LIVE VERIFIED] PR #3: `https://github.com/Mousapour-Lab/titan-control/pull/3`, باز و merge نشده. HEAD `1cb3ffff039e0a37b453bb32f346cfba839ee2d9`; base زنده `main` = `0011fc76670c8da8fa417dab4bfa1120adf2e8da`. چهار commit دارد؛ تغییر کل PR سه فایل است: `.github/workflows/windows-ci.yml`, `.github/workflows/windows-screenshots.yml`, `apps/titan-desktop/ui/main.slint`.
- [LIVE VERIFIED] PR #1 در `2026-12-25T12:47:42Z` و PR #2 در `2026-12-25T14:39:01Z` ادغام شدند. فهرست Releaseهای GitHub در بررسی زنده خالی بود.
- [LIVE VERIFIED] local working copy `/home/ubuntu/TITAN-Control` clean است اما HEAD آن `e92aa2aefc4726cd01b6f38d5062c125a24cc1cb` و با `main` زنده فرق دارد؛ دست‌نخورده، reset یا sync نشده. Clone مستقل `/tmp/titan-doc-archive/repo` برای همین مأموریت روی branch مستندات کار می‌کند؛ clone قدیمی `/home/ubuntu/TITAN-Control` دست‌نخورده، reset یا sync نشده است.
- [HISTORICAL EVIDENCE] مالک دربارهٔ Milestone 1، Milestone 2 و ارسال گزارش/PDF درخواست‌های متوالی داده است. PRها و اسناد فعلی فقط بخش‌هایی از تاریخ واقعی GitHub را ثابت می‌کنند؛ از مکالمه یا عنوان milestone به‌تنهایی نمی‌توان کامل‌بودن milestone را نتیجه گرفت.

### ممیزی Milestoneها

| مورد | وضعیت مستند | شواهد | آنچه اثبات نمی‌شود |
|---|---|---|---|
| Milestone 1 | [OWNER CONFIRMED] درخواست پیاده‌سازی شده؛ [LIVE VERIFIED] PR #1 با تغییرات foundation/telemetry/CI ادغام شد، و PRهای بعدی اجزای دیگر را افزودند. | تاریخچهٔ مالک؛ PR #1 و diff/commitهای فهرست‌شده در [`PROJECT_HISTORY.md`](PROJECT_HISTORY.md) و [`SOURCE_INDEX.md`](SOURCE_INDEX.md). | نام/معیار پذیرش رسمی Milestone 1، تطبیق کامل همهٔ deliverableهای معماری، و پذیرش نهایی مالک از شواهد در دسترس احراز نشد؛ «Milestone 1 کامل» نتیجه‌گیری نمی‌شود. |
| Milestone 2 | [OWNER CONFIRMED] مالک شروع Milestone 2 و گزارش PDF را خواست؛ [HISTORICAL EVIDENCE] فایل گزارش Milestone 2 با نام `Milestone-2-Implementation-Report-fa.pdf` در فهرست Artifactهای Task دیده شده است. | پیام مالک و index فایل‌های تاریخی Task؛ existence فایل در index به معنی بررسی/پذیرش محتوا نیست. | پیاده‌سازی کامل Milestone 2، محتوای PDF، انطباق سورس با آن، و پذیرش نهایی از این مدرک به‌تنهایی ثابت نمی‌شود؛ تا بازیابی و بررسی خود فایل، جزئیات محتوا `[UNKNOWN]` است. |
| مأموریت مستندسازی جاری | [OWNER CONFIRMED] تهیهٔ ۷ سند، QA و انتشار/آرشیو محدود مجاز شده است؛ نتیجهٔ جاری: هفت سند QA شدند، در PR #4 قرار دارند، و نسخه‌های نهایی‌شان در Drive با API تأیید شده‌اند؛ جزئیات در `SOURCE_INDEX.md` است. | Task Card جاری، بندهای ۱۱–۱۶؛ نتیجهٔ Drive/GitHub پس از عمل باید جدا ثبت شود. | تا دریافت ID/URL و verification واقعی، هیچ فایل Drive یا PR مستنداتی تحویل‌شده تلقی نمی‌شود. |

## مجوزها، تصمیم‌ها و ریسک

- [OWNER CONFIRMED] مأموریت فعلی ایجاد هفت Markdown فارسی، QA، آرشیو در Drive با ساختار ۹ زیرپوشه و انتشار مستندات GitHub در مسیر `docs/project-governance/` روی branch مستقل و PR مستقل، فقط در صورت مقصد روشن و write access است. Merge ممنوع.
- [LIVE VERIFIED] GitHub repository API در ۲۰۲۶-۱۲-۲۶ نشان داد حساب احراز‌شده `push=true`; `main` زنده `0011fc...`, protection=false. این فقط امکان فنی را ثابت کرد؛ انتشار واقعی بعداً در branch مستندات و PR #4 انجام شد. PR باز و ادغام‌نشده است.
- [OWNER CONFIRMED] هیچ source/workflow/runner/secret/PR فعلی/main نباید تغییر کند؛ workflow اجرا، merge، نصب runner یا feature work خارج از این مأموریت است.
- [UNKNOWN] `INC-001 — OPEN / UNRESOLVED`: انتساب مجوزی commit مربوط به Workflow نهایی PR #3؛ هیچ داوری قطعی در این اسناد انجام نمی‌شود.
- [LIVE VERIFIED] License manifest پروژه `UNLICENSED` است و مجوز نهایی انتشار/انتساب محتوا روشن نیست؛ این ریسک باید پیش از release حل شود.

### وضعیت آرشیو و انتشار مستندات

- [LIVE VERIFIED] آرشیو Drive `TITAN_Control_Project_Archive` ساخته شده و ۹ زیرپوشهٔ دقیق Task Card از API فهرست‌خوانی شدند. ۴۹ فایل اولیه به‌علاوهٔ manifest checksum (مجموعاً ۵۰) با ID/name/parent/webViewLink/size/MD5 تأیید شده‌اند. فایل manifest شامل SHA-256 محلی هر فایل است.
- [LIVE VERIFIED] آدرس آرشیو: `https://drive.google.com/drive/folders/1LHqxeBrKLaRtAeYtz8wBDe7uWzP-uUty`; فایل manifest: `https://drive.google.com/file/d/1b81hEzJaWnjkHUaKgoqH-Xf9wY_CRdF7/view?usp=drivesdk`.
- [LIVE VERIFIED] ۴۹ فایل نخست شامل شش سند اصلی به‌جز `SOURCE_INDEX.md`، README آرشیو، ۳۳ گزارش تاریخی و ۹ فایل evidence بودند. پس از آن هفت سند نسخه‌دار و manifest checksum تکمیلی افزوده و API-verify شدند؛ نسخه‌های قدیمی نگه داشته شدند.
- [LIVE VERIFIED] PR #4 و Drive archive تکمیل شده‌اند؛ PR هنوز owner review/merge ندارد. این مأموریت هیچ source code یا Workflow را تغییر نداده و هیچ CI/Workflow/GUI Probe یا تست محصول اجرا نکرده است.

## گام‌های نزدیک

1. [OWNER ACTION] مالک PR #4 را بازبینی کند؛ merge در مجوز این مأموریت نبوده است.
2. [OWNER ACTION] در صورت نیاز به اقدام محصولی/CI/GUI Probe، دامنه و مجوز جداگانه تعیین کند.
3. [OWNER CONFIRMED] مأموریت مستندسازی پس از QA، آرشیو و انتشار محدود متوقف می‌شود؛ اجرای محصول/Workflow انجام نشده است.

## پیوست ممیزی تفصیلی صفحات و Themeها

وضعیت‌های زیر فقط از واژگان مجاز Task Card استفاده می‌کنند. `CI Tested` در این پیوست یعنی workspace build/test اجراشده در GitHub Actions سبز بوده؛ این عبارت به معنی visual integration یا hardware verification صفحه نیست.

### Overview

- **وضعیت:** [LIVE VERIFIED] `Implemented`; [LIVE VERIFIED] `CI Tested` در سطح workspace؛ نه `Integration Tested` بصری و نه `Hardware Verified`.
- **هدف/درخواست مالک:** نمایش خلاصهٔ وضعیت و telemetry سخت‌افزار؛ نیازمندی عددهای تصویر مرجع telemetry واقعی محسوب نمی‌شود.
- **UI:** [LIVE VERIFIED] پنل داده‌محور و کارت‌های metric وجود دارد؛ تم فعلی ثابت Vice City-inspired.
- **Backend/دادهٔ واقعی قابل‌دسترسی:** [LIVE VERIFIED] از snapshot/provider؛ CPU utilization و memory و اطلاعات پایه GPU در صورت پشتیبانی محیط Windows/NVML.
- **تست:** [LIVE VERIFIED] CI Windows شامل compile، test workspace و ۲۱ تست؛ تست بصری/اندازه‌گیری screenshot کامل ندارد.
- **وابستگی/محدودیت/ناتمام:** Windows provider/driver؛ sensorهای unsupported نباید به ۰ تبدیل شوند؛ screenshot run قدیمی بریده و صرفاً Overview است.
- **شاهد/گام بعد:** `main.slint` در `1cb3ffff...`, بخش Overview؛ GUI Probe معتبر و capture کامل لازم است.

### Hardware

- **وضعیت:** [LIVE VERIFIED] `Implemented`; [LIVE VERIFIED] `CI Tested` در سطح workspace؛ `Hardware Verified` انجام نشده.
- **هدف/درخواست مالک:** فهرست واقعی قطعات و سنسورها؛ GPU/BIOS دادهٔ واقعی یا Unsupported/Unavailable.
- **UI:** [LIVE VERIFIED] پنل‌های CPU/GPU/motherboard/BIOS/storage وجود دارد؛ برخی متن‌ها overflow/clipping دارند.
- **Backend/دادهٔ واقعی قابل‌دسترسی:** [LIVE VERIFIED] Windows API، WMI برای motherboard/BIOS/storage، NVML پایه برای GPU؛ فقط مقادیر provider.
- **تست:** workspace CI سبز؛ هیچ Hardware capture در Artifactها و هیچ target-machine verification.
- **وابستگی/محدودیت/ناتمام:** Windows/WMI/NVML/driver؛ CPU temperature/power، memory temperature و fan RPM unsupported؛ GPU BIOS, clocks, power, driver version اثبات نشده‌اند.
- **شاهد/گام بعد:** `providers/windows.rs`, `main.slint`; capture مستقل Hardware و hardware matrix لازم است.

### Gaming

- **وضعیت:** [LIVE VERIFIED] `Planned`; route/navigation در `CI Tested` از طریق state mapping، اما feature page نیست.
- **هدف/درخواست مالک:** اطلاعات/حالت بازی در طرح محصول کلی؛ نیازمندی مشخص per-game در شواهد موجود محدود است.
- **UI/Backend/داده:** placeholder؛ بازی فعال، process recognition یا gaming telemetry اثبات نشده.
- **تست:** navigation mapping test در `state.rs` و workspace CI؛ feature integration وجود ندارد.
- **وابستگی/محدودیت/ناتمام:** تعریف process/game source، privacy و sampling policy.
- **شاهد/گام بعد:** `main.slint` placeholder و `state.rs`; requirements/acceptance پیش از implementation.

### Performance

- **وضعیت:** [LIVE VERIFIED] `Planned`; route در `CI Tested`، قابلیت صفحه پیاده‌سازی نشده.
- **هدف/درخواست مالک:** تحلیل performance/تاریخچه؛ budgetهای performance صرفاً هدف طراحی‌اند.
- **UI/Backend/داده:** placeholder؛ Performance history, benchmark, PresentMon/ETW در کد بررسی‌شده اثبات نشده‌اند.
- **تست:** فقط navigation mapping و workspace CI؛ benchmark/latency/runtime test وجود ندارد.
- **وابستگی/محدودیت/ناتمام:** تعریف sampling, frame-time source و storage/retention.
- **شاهد/گام بعد:** placeholder در `main.slint`; طراحی و budget test جدا.

### Cooling & GPU

- **وضعیت:** [LIVE VERIFIED] `Planned`; route در `CI Tested`; GPU base provider feature مشترک `Implemented` است، اما پنل Cooling & GPU تکمیل نشده.
- **هدف/درخواست مالک:** GPU model/VRAM/utilization/temperature/clock/power/fan/driver/BIOS/NVIDIA capabilities، همه read-only.
- **UI/Backend/داده:** صفحه placeholder؛ provider پایه model/utilization/memory/core temperature؛ fan RPM، clock، power، GPU BIOS/driver version و control paths اثبات نشده‌اند.
- **تست:** workspace CI فقط؛ GPU vendor/driver hardware run انجام نشده.
- **وابستگی/محدودیت/ناتمام:** NVML/driver/NVIDIA hardware برای subset؛ vendor coverage unknown. هیچ fan/voltage/overclock write مجاز نیست.
- **شاهد/گام بعد:** `providers/windows.rs`; field-by-field API support matrix و NVIDIA hardware test.

### Network

- **وضعیت:** [LIVE VERIFIED] `Planned`; navigation mapping در `CI Tested`؛ DNS feature وجود ندارد.
- **هدف/درخواست مالک:** DNS provider catalog, official IPv4/IPv6, categories, endpoint validation, DNS resolution benchmark (Average/Median/P95/Timeout/Success Rate) و انتخاب.
- **UI/Backend/داده:** placeholder؛ DNS resolver/catalog/network benchmark در سورس مشاهده‌شده نیست.
- **تست:** route test و workspace CI؛ network benchmark یا endpoint health test انجام نشده.
- **وابستگی/محدودیت/ناتمام:** network/ISP/region/cache/official sources؛ resolution time برابر ICMP Ping نیست؛ کل جهان پوشش داده نمی‌شود.
- **شاهد/گام بعد:** `main.slint`; catalog source verification و network test plan؛ OS DNS read-only.

### Overlay

- **وضعیت:** [LIVE VERIFIED] `Planned`; navigation mapping در `CI Tested`.
- **هدف/درخواست مالک:** در product scope اولیه overlay مطرح شده؛ جزئیات/محدودهٔ قابل‌پذیرش در شواهد حاضر کافی نیست.
- **UI/Backend/داده:** placeholder؛ overlay window, rendering/hook و data source اثبات نشده.
- **تست:** navigation only؛ هیچ Windows overlay integration test.
- **وابستگی/محدودیت/ناتمام:** Windows composition, permissions, GPU/game compatibility و privacy.
- **شاهد/گام بعد:** placeholder در `main.slint`; requirements/compatibility matrix پیش از design.

### Recording

- **وضعیت:** [LIVE VERIFIED] `Planned`; navigation mapping در `CI Tested`; recording integration وجود ندارد.
- **هدف/درخواست مالک:** ضبط واقعی Screen/Window/Monitor، Start/Stop/Pause، resolution/FPS/quality/format/path، duration/file size، free space، FFmpeg/NVENC در صورت پشتیبانی، encoder/resource status، recovery و playable output.
- **UI/Backend/داده:** placeholder؛ FFmpeg, capture backend, output video و playback validation در سورس/CI یافت نشد.
- **تست:** فقط navigation/workspace CI؛ هیچ ویدیوی واقعی یا `ffprobe` test.
- **وابستگی/محدودیت/ناتمام:** capture API, FFmpeg distribution/license, NVENC hardware, disk/privacy.
- **شاهد/گام بعد:** placeholder؛ PoC و licensing/privacy acceptance جدا لازم است.

### System

- **وضعیت:** [LIVE VERIFIED] `Planned`; navigation mapping در `CI Tested`.
- **هدف/درخواست مالک:** بخش سیستم در نام/معماری محصول؛ fields تفصیلی page-specific هنوز با شواهد موجود مشخص نشده.
- **UI/Backend/داده:** placeholder؛ داده‌های سیستم محدود به providerهای فعلی و نه panel کامل.
- **تست:** route mapping/workspace CI؛ system integration test کامل نیست.
- **وابستگی/محدودیت/ناتمام:** Windows APIs/WMI و status/error policy.
- **شاهد/گام بعد:** placeholder و provider source؛ تعیین scope field-by-field.

### History

- **وضعیت:** [LIVE VERIFIED] `Planned`; navigation mapping در `CI Tested`.
- **هدف/درخواست مالک:** نمایش history؛ retention/privacy/storage باید تعریف شود.
- **UI/Backend/داده:** placeholder؛ SQLite یا تاریخچهٔ persistent در سورس بررسی‌شده وجود ندارد.
- **تست:** route mapping/workspace CI؛ database logic/integration موجود نیست.
- **وابستگی/محدودیت/ناتمام:** DB choice/retention/export/privacy؛ SQLite صرفاً در نیازمندی/طرح است.
- **شاهد/گام بعد:** placeholder و tree؛ policy/retention design و storage tests.

### Settings

- **وضعیت صفحه:** [LIVE VERIFIED] `Planned`; **Config subsystem:** [LIVE VERIFIED] `Implemented` و `CI Tested` برای فیلدهای فعلی.
- **هدف/درخواست مالک:** انتخاب Theme و persist پس از restart؛ تنظیمات پایهٔ موجود نیز حفظ شود.
- **UI/Backend/داده:** صفحه placeholder؛ `AppConfig` فقط `language`, `start_minimized`, `launch_at_startup`; Theme selector/config ندارد.
- **تست:** config default, TOML round-trip و invalid language unit tests در workspace CI؛ Settings UI و Theme persistence آزمون نشده.
- **وابستگی/محدودیت/ناتمام:** config migration, safe fallback, theme state binding.
- **شاهد/گام بعد:** `config.rs`, `main.slint`; ThemeId/default/invalid/old-config/restart tests.

## ممیزی صریح سه Theme

| Theme | UI/token وضعیت | از Settings انتخاب؟ | TOML ذخیره؟ | بعد از Restart حفظ؟ | پوشش ۱۱ صفحه | وضعیت مجاز |
|---|---|---|---|---|---|---|
| Vice City | [LIVE VERIFIED] palette و ظاهر ثابت در Slint؛ رنگ‌ها/کارت‌ها روی layout فعلی به‌کار رفته‌اند | خیر | خیر | خیر | ظاهر ثابت به root/placeholder هم اعمال می‌شود؛ تغییر پویا یا تست تمام ۱۱ صفحه وجود ندارد | static styling: `Implemented`; selectable theme: `Planned` |
| Cyberpunk | [LIVE VERIFIED] token set/skin دیده نشد؛ [OWNER CONFIRMED] dark charcoal, magenta, electric cyan, limited purple, industrial futuristic | خیر | خیر | خیر | هیچ پوشش اجرایی وجود ندارد | `Not Started` |
| Rainbow Six Siege Tactical | [LIVE VERIFIED] token set/skin دیده نشد؛ [OWNER CONFIRMED] graphite/charcoal, muted tactical yellow, neutral white/grey, professional/minimal, no neon | خیر | خیر | خیر | هیچ پوشش اجرایی وجود ندارد | `Not Started` |

هر سه باید در پایان، از Settings انتخاب و پس از restart بازیابی شوند، تمام ۱۱ صفحه را پوشش دهند و بدون logo/artwork/game assets اختصاصی باشند؛ هنوز معیارها اجرا نشده‌اند.

## Target hardware مالک — هدف آزمون، نه نتیجهٔ آزمون

- [OWNER CONFIRMED] CPU: Intel Core i5-13600K.
- [OWNER CONFIRMED] GPU: NVIDIA RTX 4070 SUPER 12GB, Gigabyte Gaming OC.
- [OWNER CONFIRMED] Motherboard: Gigabyte Z790؛ مدل دقیق و BIOS version هنوز نیازمند تأیید.
- [OWNER CONFIRMED] RAM: Corsair Vengeance 32GB DDR5-6000.
- [OWNER CONFIRMED] OS: Windows 11.
- [UNKNOWN] هیچ hardware verification این دستگاه در این مأموریت انجام نشده؛ مشخصات هدف را پیش‌فرض تست‌های CI نکن.

## معماری: موجود در برابر درخواست/عدم‌اثبات

| موضوع Task Card | خط پایهٔ بررسی‌شده | وضعیت |
|---|---|---|
| Windows APIs / PDH / WMI | `GetSystemTimes`, `GlobalMemoryStatusEx`, `GetPerformanceInfo`, `GetProcessMemoryInfo`, WMI استفاده شده؛ PDH در کد بررسی‌شده دیده نشد | بخشی `Implemented`; PDH `Planned/Unknown` |
| NVML / NVAPI | `nvml-wrapper` برای GPU پایه؛ NVAPI در tree جست‌وجوشده اثبات نشده | NVML subset `Implemented`; NVAPI `Not Started` |
| PresentMon / ETW | در کد/وابستگی مشاهده‌شده اثبات نشده | `Not Started` |
| FFmpeg / NVENC | recording/FFmpeg/NVENC وجود ندارد | `Not Started` |
| SQLite | persistence/history درخت بررسی‌شده ندارد | `Not Started` |
| Network APIs / DNS / ETW | DNS benchmark/provider دیده نشده | `Not Started` |
| SMBIOS | WMI identity fields board/BIOS خوانده می‌شود؛ همهٔ SMBIOS fields نه | `Implemented` برای identity subset؛ باقی `Unsupported/Unknown` |
| Sensor Provider Strategy | `HardwareProvider`, Windows/non-Windows provider, `SensorReading` status model | `Implemented`; vendor/hardware breadth نامعلوم |

## کیفیت و بودجهٔ عملکرد

- [OWNER CONFIRMED] No fake telemetry; read-only by default; graceful degradation; optional integrations نباید برنامه را crash کنند؛ adaptive polling/shared provider reads/bounded channels/lazy initialization؛ pause sampling when hidden؛ accurate error/stale handling.
- [LIVE VERIFIED] status model `Valid/Stale/Unsupported/Unavailable/Error`، finite-number validation، bounded latest-value channel، shutdown timeout و panic recovery در scheduler/provider tests موجود است؛ sampling intervals `Idle=10s, Normal=3s, Gaming=1s` تعریف شده و app با Normal آغاز می‌شود.
- [UNKNOWN] auto-pause هنگام hidden، lazy-init همهٔ integrationها، shared-read guarantee، idle RAM/CPU/disk write limits در سورس/metric run اثبات نشده است. آزمون اندازه‌گیری performance در این مأموریت اجرا نشد.
- [OWNER CONFIRMED] هدف طراحی، نه اندازه‌گیری: Idle RAM حدود `≤50MB`; average CPU `<0.5%`; پس از settling نزدیک صفر disk writes.

## ماتریس پنج سطح تست

| قابلیت | Software-only | Windows environment | Network environment | GPU/vendor-specific | Target hardware |
|---|---|---|---|---|---|
| Theme/config/navigation | unit/state/TOML/invalid fallback | Slint/Windows UI smoke | — | — | optional usability/contrast |
| DNS discovery/benchmark | catalog/percentile/timeout mocks | resolver integration | لازم برای latency واقعی؛ هر run contextual | — | لازم نیست |
| Recording | state machine/file validation fixtures | actual capture/playback | — | NVENC test optional | perf/encoder capability |
| GPU Center | mock/status mapping | WMI/NVML loading | — | لازم برای sensors و driver | لازم برای مالک target |
| BIOS/Motherboard | parser/status mapping | WMI/SMBIOS API behavior | — | — | لازم برای actual board/UEFI/TPM values |
| GUI Probe | manifest/PNG schema/test parser | interactive window/navigation/capture | — | display driver | بهترین تأیید visual نهایی، ولی runner معتبر لازم |

همهٔ پنج سطح در Task Card هستند؛ ستون‌های غیرضروری برای یک قابلیت با خط تیره مشخص شده‌اند. `CI Tested` را با `Hardware Verified` یکی ندان.

## منابع اصلی

فهرست دقیق و شناسه‌دار در [`SOURCE_INDEX.md`](SOURCE_INDEX.md). برای شواهد تفصیلی و محدودیت استدلال، [`EVIDENCE_AND_LIMITATIONS.md`](EVIDENCE_AND_LIMITATIONS.md) را ببینید.

## به‌روزرسانی تحویل مستندات — ۲۰۲۶-۱۲-۲۶

- [LIVE VERIFIED] هفت Markdown فارسی در commit `2902c60b3a6a4c6b6b7df2b41bd335f181495fbd` روی branch مستقل `docs/titan-master-documentation-20261226` push و به‌صورت PR #4 (`https://github.com/Mousapour-Lab/titan-control/pull/4`) برای بازبینی باز شدند. PR #4 باز و ادغام‌نشده است؛ فقط هفت فایل `docs/project-governance/` را تغییر می‌دهد. `main` همچنان روی `0011fc76670c8da8fa417dab4bfa1120adf2e8da` و PR #3 باز و ادغام‌نشده است.
- [LIVE VERIFIED] commit شامل `[skip ci]` بود؛ طبق مستند رسمی GitHub این نشانگر workflowهای `push` و `pull_request` را skip می‌کند. پس از push، Actions API هیچ runی با SHA این commit نشان نداد. هیچ CI، Workflow، GUI Probe، تست محصول یا build در این مأموریت اجرا نشد.
- [LIVE VERIFIED] هفت فایل نسخه‌دار `*_20261226_v1.md` در پوشه‌های مربوط Drive بارگذاری و جداگانه با API از نظر ID، name، parent، `webViewLink`, MIME، size و MD5 تأیید شدند. فایل‌های پیشین/نسخه‌های هم‌نام حذف یا بازنویسی نشدند. فهرست دقیق و checksumها در Source Index/manifest تکمیلی همین آرشیو ثبت می‌شوند.
- [LIVE VERIFIED] پوشهٔ آرشیو: https://drive.google.com/drive/folders/1LHqxeBrKLaRtAeYtz8wBDe7uWzP-uUty. Source Index نسخهٔ منتشرشده، لینک واقعی PR و ارجاعات Drive را ارائه می‌کند.

این به‌روزرسانی، یادداشت‌های زمانی قبلی دربارهٔ «در حال تدوین» یا «هنوز بارگذاری نشده» را به‌عنوان snapshotهای پیش از انتشار حفظ می‌کند و وضعیت نهایی فعلی را در این بخش ثبت می‌کند. `INC-001 — OPEN / UNRESOLVED` بدون تغییر باز می‌ماند.
