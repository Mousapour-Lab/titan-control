# نقشهٔ راه محصول — TITAN Control

**وضعیت سند:** برنامه‌ریزی؛ اجرای feature مجوز داده نشده است.
**مبنای وضعیت جاری:** سورس PR #3 در `1cb3ffff...` و runهای GitHub تا ۲۰۲۶-۱۲-۲۶.
**قاعده:** وضعیت فعلی (Implemented/CI-tested/Hardware-verified/Unsupported/Planned) از پیشنهاد آینده جداست.

## اولویت‌های مالک و نظم پیشنهادی

- [OWNER CONFIRMED] ترتیب اعلام‌شدهٔ مالک برای کارهای بعدی: (۱) قابل‌اعتمادکردن GUI Probe و اثبات screenshot واقعی، (۲) Theme Management مرکزی، (۳) پیاده‌سازی/بررسی سه Theme، (۴) مستندات و آماده‌سازی Release.
- [OWNER CONFIRMED] DNS benchmark باید Read-only باشد. GPU و BIOS/Motherboard نیز Read-only؛ هیچ تغییر DNS سیستم، firmware/BIOS، ولتاژ، فرکانس، overclock یا fan control انجام نشود.
- [ASSISTANT RECOMMENDATION] قابلیت‌های DNS، GPU، BIOS و Recording در roadmap پس از اولویت‌های مالک قرار گرفته‌اند، اما برای Release باید safety, hardware, privacy, licensing و پذیرش جداگانه تعریف شود.
- [ASSISTANT RECOMMENDATION] هیچ مرحلهٔ توسعه با «UI آماده است» پذیرفته نشود مگر دادهٔ واقعی با status مناسب، آزمون مرتبط و مدرک قابل‌بازتولید داشته باشد.

## خط پایهٔ فنی

- [LIVE VERIFIED] Workspace Rust 2024؛ Slint 1.19.1؛ برنامهٔ اصلی در `apps/titan-desktop`؛ Windows provider از `windows-sys`, WMI و `nvml-wrapper` استفاده می‌کند.
- [LIVE VERIFIED] `state.rs` مدل ناوبری ۱۱ صفحه را پیاده می‌کند؛ Overview/Hardware رابط داده‌محورند، ۹ صفحه placeholder.
- [LIVE VERIFIED] Theme فعلی صرفاً ظاهر ثابت Vice City-inspired است؛ config TOML Theme ذخیره نمی‌کند.
- [LIVE VERIFIED] CI فعلی format/check/test/build و artifact upload را اجرا می‌کند؛ ۲۱ تست در دو run بررسی‌شده موفق بودند. GUI Probe جداست و آخرین اجرای بررسی‌شده capture نکرده است.

## فاز 0 — کنترل شواهد و اسناد

**خروجی:** همین مجموعهٔ هفت سند با QA، Drive archive و در صورت write access، branch/PR مستنداتی.
**ملاک پذیرش:** همهٔ ادعاهای مهم برچسب و منبع؛ `INC-001` باز؛ هیچ commit کد محصول، workflow یا run تازه انجام نشده؛ هر URL/ID واقعی تأیید شده است.
**وابستگی/ریسک:** دسترسی Drive/GitHub، صحت reference time، حفظ فایل‌های تاریخی.
**وضعیت:** [LIVE VERIFIED] فاز ۰ تکمیل شد: هفت Markdown QA شدند؛ آرشیو Drive با ۹ زیرپوشه، نسخه‌های نهایی هر هفت سند و manifest تکمیلی از API تأیید شدند؛ PR #4 فقط همین هفت مسیر را دارد و باز/ادغام‌نشده است. هیچ محصول، CI، Workflow، GUI Probe یا تست محصول اجرا نشد. اقدام بعدی در این فاز فقط بازبینی PR توسط مالک است؛ merge مجوز جداگانه می‌خواهد.

## فاز 1 — GUI Probe قابل‌اثبات

**وضعیت اکنون:** [LIVE VERIFIED] run `51950410386` به‌خاطر geometry fail شد؛ Overview/Hardware navigation و screenshot انجام نشدند. Run `51811143975` PNG واقعی Overview دارد ولی 1256×819 پنجره در desktop 1024×768 جا نشده و capture بریده است. علت دقیق shell exit قدیمی قطعی نیست.

**فایل‌های فعلی که درگیر خواهند شد (پیشنهاد، نه مجوز):** `.github/workflows/windows-screenshots.yml`, `apps/titan-desktop/ui/main.slint`; source Rust فقط اگر برای logging/navigation لازم شود، پس از بررسی دقیق APIهای موجود.

**کار پیشنهادی:**
1. در runtime نمایشگر و modeهای واقعی را بخوان؛ resolution دلخواه را بدون enumerate/validate درخواست نکن. اجرای Probe باید از failure mode بدون تغییر display بازگردد.
2. geometry پنجره و client area را نسبت به work area معتبر بسنج؛ اگر محصول پنجرهٔ قابل resize دارد، فقط test harness/Probe را resize کند. پشتیبانی واقعی Slint/window handle باید ابتدا اثبات شود؛ کوچک‌کردن frame بدون re-layout قابل قبول نیست.
3. navigation از event واقعی برنامه انجام شود و log تازهٔ صفحه/transition اثبات کند؛ query از وضعیت UI به‌تنهایی کافی نیست.
4. از Overview و Hardware جداگانه PNG capture کن؛ هر دو باید ابعاد client area، PNG signature، SHA-256، non-black/blank، crop/clipping و محتوای کامل قابل‌خواندن داشته باشند.
5. manifest شامل commit/run, session/display dimensions+mode, DPI, window/client rect, active page, timestamps, exit codes per process, capture paths/hash/dimensions, clipped-content validation, errors/warnings باشد.
6. exit-code logic هر child process را بلافاصله snapshot کن؛ diagnosticهایی مثل `query.exe user` شرط success نشوند. یک کد مرکزی و قابل‌ممیزی در انتهای step نتیجه را تعیین کند.

**معیار پذیرش:** هر دو screenshot واقعی و مستقل؛ navigation event جدید در log؛ manifest کامل؛ PNG decode/signature/hash pass؛ geometry در display/work area؛ هیچ UI crop/black/empty؛ app و probe exit code صفر؛ اگر هر شرط fail شد run واضحاً fail و هیچ screenshot نامعتبر به‌عنوان pass ارائه نشود.

**CI و hardware:** build/PowerShell/parser/manifest/schema/PNG checks قابل تست نرم‌افزاری؛ واقعی‌بودن Windows interactive desktop، mode انتخاب‌شده، DWM/driver/monitor، و rendering محتوا نیازمند Windows runner/GUI session واقعی است. GitHub-hosted-runner فقط وقتی قابل قبول است که هر run mode را واقعاً گزارش و geometry pass کند؛ Self-hosted isolated runner گزینهٔ مشروط، نه پیش‌فرض روی PC مالک.

**وابستگی/ریسک:** hosted runner variability؛ multi-monitor/DPI scaling؛ app min-size; test UI re-layout; injection input security.
**مجوز:** فقط پس از مجوز جداگانه برای workflow run یا runner setup.

## فاز 2 — Theme Manager و persistence

**وضعیت اکنون:** [LIVE VERIFIED] static Vice City palette؛ `AppConfig` fields: `language`, `start_minimized`, `launch_at_startup`; انتخاب Theme/persistence موجود نیست.

**فایل‌های مبنا:** `apps/titan-desktop/src/config.rs`, `main.rs`, `state.rs`, `apps/titan-desktop/ui/main.slint`, config tests. نام فایل manager جدید تا تأیید design/API نباید به‌عنوان فایل موجود معرفی شود.

**طرح پیشنهادی:**
1. مدل `ThemeId` نوع‌دار با سه شناسهٔ ثابت و قابل‌serialize؛ `Default` امن.
2. یک منبع token مرکزی (`color`, `surface`, `border`, `text`, `accent`, `spacing`, `radius`, `typography`, focus/hover/disabled) با mapping برای Rust و Slint؛ جلوگیری از رنگ‌های پراکنده در صفحه.
3. root window/theme property در Slint دریافت شود و تمام ۱۱ صفحه از همان tokens استفاده کنند؛ route/navigation مستقل بماند.
4. Settings selector سه گزینه، حفظ رفتار locale؛ config field با `serde` default/migration؛ load مقدار نامعتبر را به default کنترل‌شده برگرداند و log غیرحساس بدهد.
5. write atomic مطابق الگوی config موجود؛ تست round trip، missing, invalid, backward compatibility, restart/load, every-token mapping.

**معیار پذیرش:** هر Theme روی تمام ۱۱ صفحه بدون mixed palette؛ restart انتخاب را حفظ کند؛ فایل config قدیمی load شود؛ مقدار نامعتبر crash نکند و پیش‌فرض واضح داشته باشد؛ هیچ عدد سخت‌افزاری ساختگی برای تکمیل کارت‌ها ساخته نشود.

**تست‌ها:** Rust unit tests serialize/deserialize; Slint compile; UI tests/state; screenshot golden/comparison واقعی برای ۳ Theme×۱۱ page (یا coverage توافق‌شده); contrast/accessibility audit. Golden screenshot در runner معتبری تولید شود و مجوز artwork بررسی شود.

**وابستگی/ریسک:** API اتصال Rust-Slint؛ دسترسی‌پذیری، کنتراست؛ config migration؛ استفاده از واژه/لوگوی بازی‌ها و آثار مالکیت‌دار.
**وضعیت آزمون:** بخش config/state unit tests در Windows CI موجود است؛ Theme test هنوز وجود ندارد.

## فاز 3 — اعمال و اعتبارسنجی سه Theme

**Vice City / Cyberpunk / Rainbow Six Siege Tactical:** [OWNER CONFIRMED] سه ظاهر موردنیاز؛ [LIVE VERIFIED] فقط ظاهر ثابت Vice City-inspired فعلی موجود است. دو Theme دیگر و مدیریت تغییر آن‌ها Planned.

**طرح:** token set مستقل و قابل‌تست؛ layout/spacing/semantic color مشترک؛ رنگ‌ها فقط decorative باشند، نه encoding انحصاری وضعیت سالم/خطر؛ focus/keyboard states مشترک. از لوگو/artwork/shader یا asset مالکیت‌دار بدون مجوز استفاده نشود.

**پذیرش:** selector/settings درست؛ انتخاب و persistence؛ ۱۱ صفحه کامل؛ contrast و readable typography؛ state colors مستقل از Theme؛ screenshot واقعی هر set؛ no unsupported field masquerading as zero/valid.
**وابستگی:** فاز 2؛ asset/licensing signoff مالک.

## فاز 4 — DNS Discovery و Benchmark (Read-only)

**اکنون:** [LIVE VERIFIED] صفحه Network placeholder؛ resolver/provider catalog و benchmark در سورس اثبات نشده است.

**ساختنی:** catalog با provider name, IPv4/IPv6, country/region (فقط طبق منبع رسمی), category (public/security/family/privacy), official reference URL, checked-at, endpoint test status؛ endpoint selection برای benchmark.

**Benchmark پیشنهادی:** DNS queryهای کنترل‌شده با domainهای بی‌خطر و cache-aware procedure؛ اندازه‌گیری average, median, P95, timeout, success rate per resolver; repeated rounds, warm/cold/cache labels; timestamp, network/region metadata, sample count. نتایج فقط برای زمان/شبکهٔ آزمایش قابل قیاس‌اند؛ رتبه‌بندی جهانی ادعا نشود.

**سیاست/پذیرش:** فقط DNS query؛ هیچ registry/system resolver setting تغییر نکند. IP از endpoint رسمی provider تأیید شود، دستی حدس زده نشود. Timeoutها حذف نشوند. IPv4/IPv6 جدا گزارش شود.

**تست:** parser/catalog validation، deterministic fake resolver در unit tests، timeout/retry and cancellation tests، Windows/network integration با external dependency به‌صورت opt-in.
**وابستگی/ریسک:** DNS filtering/ISP, captive portal, privacy of query names, legal/terms, library license. [ASSISTANT RECOMMENDATION] resolver library choice در implementation stage با audit جدا انجام شود؛ هیچ libraryی فعلی اعلام نمی‌شود.

## فاز 5 — GPU Center (فقط نمایش Read-only)

**اکنون:** [LIVE VERIFIED] NVML پایه برای device/model/UUID, utilization, memory used/total و core temp در صورت دسترسی؛ موارد دیگر در provider اثبات نشده‌اند.
**ساختنی:** driver version, BIOS version, clocks, power, fan RPM/status, encode/decode capabilities فقط اگر API رسمی/driver این فیلد را می‌دهد؛ وضعیت `Unsupported`/`Unavailable`/`Error` صریح. تنظیم قابل‌خواندن، فقط label/value read-only.

**پذیرش:** هیچ کنترل یا write API در UI/provider؛ تست fallback بدون NVIDIA و نبود NVML؛ target matrix واقعی با GPU vendors/driver versions; log privacy.
**CI:** compile/mock/provider/unit tests؛ hardware-in-loop لازم برای NVML/driver/fan/BIOS exact values.
**وابستگی/ریسک:** NVML version/driver; non-NVIDIA hardware; stale sensors. [OWNER CONFIRMED] voltage/frequency/overclock/fan control ممنوع.

## فاز 6 — BIOS & Motherboard Center (Read-only)

**اکنون:** [LIVE VERIFIED] WMI `Win32_BaseBoard` و `Win32_BIOS` برای board/BIOS identity در provider فعلی. UEFI/Secure Boot/TPM، memory speed/capacity از مسیر معتبر در این محصول تأیید نشده‌اند.

**ساختنی:** capture vendor/model/version/date، memory/CPU inventory و SMBIOS fields با null/unsupported; بررسی read-only Windows API/WMI/SMBIOS. Secure Boot/TPM فقط اگر API رسمی قابل خواندن و access مناسب باشد.

**پذیرش:** exact source path & data status; unknown not guessed; no BIOS/boot/firmware writes; different firmware vendor tests; privacy clear.
**CI:** parser/mapping mocks and Windows compile; real values need supported hardware/UEFI/TPM device matrix.
**وابستگی/ریسک:** WMI vendor variance; spoofed/stale SMBIOS; admin rights; Secure Boot state query. [OWNER CONFIRMED] BIOS, Boot config and firmware read-only.

## فاز 7 — Recording Studio واقعی

**اکنون:** [LIVE VERIFIED] `Recording` placeholder؛ FFmpeg/recording backend/output file evidence ندارد.

**ساختنی:** full display/window/monitor selection; start/pause/resume/stop; resolution/FPS/format/quality/path; duration and file size; disk free-space check; encoder/cpu/gpu status; NVENC only if supported; error handling and safe partial-file recovery.

**معیار پذیرش:** هر test produce playable video with validated container/codec/frames, actual duration/FPS, captured target/monitor, expected audio policy; pause/resume segment continuity; low-disk/interrupted process produces either finalized valid file or clearly marked recoverable partial; no silent data loss. No pretend UI-only recording.

**تست:** unit tests for config/state; ffmpeg command integration; sample video decode/ffprobe; screen capture Windows runner smoke test; hardware performance and NVENC test on compatible GPU; disk-space/error injection.
**وابستگی/ریسک:** FFmpeg licensing/distribution; desktop capture API and OS privacy; NVENC driver/GPU; sensitive screen content; disk growth. [ASSISTANT RECOMMENDATION] licensing/runtime packaging and consent design be approved before implementation.

## فاز 8 — Hardening و Release

**ساختنی:** requirements matrix, support matrix (Implemented/CI-tested/Hardware-verified/Unsupported), release checklist, license/source/asset review, reproducible artifact hashes, documentation parity with README.

**پذیرش:** no unsupported capabilities advertised; all release claims link to tests/evidence; current branch commit and artifact hash verified; no unresolved critical issues; owner approval of license, brand/artwork and release scope.

## تصمیم‌هایی که هنوز لازم‌اند

1. [UNKNOWN] مالک می‌خواهد GitHub-hosted GUI runner با mode discovery/resizing دوباره بررسی شود یا isolated self-hosted runner را تأیید کند؟ هیچ runner فعلاً نصب نشده است.
2. [UNKNOWN] مجوز پروژه و art/brand reference از چه منبعی خواهد بود؟ `UNLICENSED` در manifest فعلی.
3. [UNKNOWN] حداقل GPU vendor/Windows version support و سنسورهای موردنیاز release چیست؟
4. [UNKNOWN] دامنهٔ recording (audio capture بله/خیر، privacy, file formats) و policy نصب/بسته‌بندی FFmpeg چیست؟
5. [UNKNOWN] DNS benchmark sample domains, privacy, geographic coverage and ranking methodology باید مالک تأیید کند.

## فناوری‌ها و معماری: وضعیت زنده در برابر نیازمندی

| فناوری/لایه | وضعیت واقعی در snapshot `1cb3ffff...` | نیاز/تصمیم آتی |
|---|---|---|
| Windows APIs | [LIVE VERIFIED] `GetSystemTimes`, `GlobalMemoryStatusEx`, `GetPerformanceInfo`, `GetProcessMemoryInfo` در Windows provider | گسترش فقط برای fieldهای مشخص و status-aware؛ API choice پیش از code با منبع رسمی بررسی شود |
| PDH | [LIVE VERIFIED] در providerهای بررسی‌شده استفاده از PDH اثبات نشد | [ASSISTANT RECOMMENDATION] فقط اگر دادهٔ عملکردی موردنیاز با API فعلی قابل‌اتکا نیست |
| WMI | [LIVE VERIFIED] `Win32_BaseBoard`, `Win32_BIOS`, `Win32_DiskDrive` برای identity/storage | query timeout/failure/permission graceful; unsupported واضح |
| NVML | [LIVE VERIFIED] `nvml-wrapper` برای GPU device/model/UUID, utilization, memory, core temperature | GPU Center read-only؛ field availability با driver/hardware matrix |
| NVAPI | [LIVE VERIFIED] در سورس/وابستگی بررسی‌شده اثبات نشد | [ASSISTANT RECOMMENDATION] پیش از انتخاب API، official documentation/license/redistribution audit |
| PresentMon / ETW | [LIVE VERIFIED] در tree بررسی‌شده دیده نشد | [ASSISTANT RECOMMENDATION] تنها در صورت تعریف نیاز Gaming/Performance و ارزیابی compatibility |
| FFmpeg / NVENC | [LIVE VERIFIED] در tree/app runtime/CI ضبط یا encoding اثبات نشده | واقعی‌بودن Recording Studio، packaging/license و NVIDIA hardware test لازم است |
| SQLite | [LIVE VERIFIED] storage/history DB مشاهده نشد | schema/retention/backup/privacy و database tests پیش از feature History |
| Network APIs / DNS / ETW | [LIVE VERIFIED] DNS catalog/benchmark یا network page backend مشاهده نشد | resolver benchmark read-only؛ DNS time != ICMP ping؛ external source/region conditions ثبت شود |
| SMBIOS | [LIVE VERIFIED] WMI board/BIOS identity subset خوانده می‌شود؛ همهٔ SMBIOS fields نه | field source per-value و unsupported fallback |
| Sensor Provider Strategy | [LIVE VERIFIED] `HardwareProvider` abstraction و `SensorReading` status types موجود است | optional providers fail gracefully; no fake values; expand only after tests |

## Target Hardware و بودجهٔ عملکرد

- [OWNER CONFIRMED] Target profile اعلامی مالک: Windows 11؛ Intel Core i5-13600K؛ NVIDIA RTX 4070 SUPER 12GB Gigabyte Gaming OC؛ Gigabyte Z790 (مدل دقیق/BIOS نامشخص)؛ Corsair Vengeance 32GB DDR5-6000.
- [UNKNOWN] در این مأموریت به آن دستگاه دسترسی/اندازه‌گیری نشده؛ این profile برای آیندهٔ Hardware Verification است، نه تنظیم اجباری تمام CIها.
- [OWNER CONFIRMED] Design targets: idle RAM حدود 50MB یا کمتر، average CPU کمتر از 0.5%، و نزدیک صفر disk writes بعد از settling. [UNKNOWN] نتیجهٔ واقعی measurement ثبت نشده.
- [LIVE VERIFIED] بخشی از quality architecture در کد: status-aware telemetry (Valid/Stale/Unsupported/Unavailable/Error)، bounded latest-value channel، scheduler intervals Idle 10s/Normal 3s/Gaming 1s، graceful provider-panic handling. app با Normal شروع می‌شود.
- [UNKNOWN] auto-pause sampling when hidden، lazy initialization همهٔ optional integrations، shared-read guarantee و performance targets با دادهٔ profiler اثبات نشده‌اند.

## ماتریس لایه‌های تست لازم

این دسته‌بندی Task Card است. هر feature فقط لایه‌های واقعاً مرتبط را لازم دارد؛ دسترسی به target hardware مانع توسعهٔ unit/config/logic مستقل نمی‌شود.

| Capability | Software-only | Windows environment | Network environment | GPU/vendor-specific | Target hardware |
|---|---|---|---|---|---|
| Theme Manager/config persistence | serialization, invalid fallback, migration, state/navigation | Slint/Windows UI render/restart integration | — | — | usability/contrast confirmation اختیاری |
| DNS Discovery/benchmark | catalog validation, percentile/timeout logic, mocked resolver | Windows resolver behavior | latency/success/timeout واقعی؛ محیط/cache همراه نتیجه | — | لازم نیست |
| Recording | state machine, arguments, file parser/playability fixtures | actual display/window capture | — | NVENC test if supported | performance/quality on target |
| GPU Center | mock/status mapping, no-write-path tests | WMI/NVML library/driver loading | — | لازم برای sensors and driver | values/sensors روی مالک |
| BIOS & Motherboard | parser/status/unsupported path tests | WMI/SMBIOS/security APIs | — | — | actual board/BIOS/UEFI/TPM |
| GUI Probe | manifest schema, PNG decode/signature/hash/crop checks | interactive session/window mode/navigation/capture | — | display driver/compositor | final visual geometry on stable runner |
| History/SQLite (future) | schema/query/migration/retention | file permission/lock/disk error | — | — | hardware هدف لازم نیست |

## Definition of Done مشترک

1. وضعیت per-field صریح؛ `Unsupported`/`Unavailable` جای مقدار حدسی یا صفر ننشیند.
2. source link, test level, output/log/hash برای ادعاهای acceptance حفظ شود.
3. failure, timeout, absent GPU/driver, invalid TOML, low disk, interrupted recording و query error graceful و قابل‌گزارش باشد.
4. هیچ read-only feature مسیر write/setting mutation نداشته باشد؛ مجوزهای DNS/GPU/BIOS جدا ثبت شوند.
5. CI-tested, Windows-integrated, Network-tested, Vendor-specific و Target-hardware-verified جداگانه گزارش شوند.
6. Release docs/README فقط capability دارای evidence را ادعا کنند؛ licensing/branding/IP تعیین تکلیف شده باشد.

## خروجی‌ها و منابع

وضعیت دقیق قابلیت‌ها در [`PROJECT_LEDGER.md`](PROJECT_LEDGER.md)، evidence limits در [`EVIDENCE_AND_LIMITATIONS.md`](EVIDENCE_AND_LIMITATIONS.md)، تصمیم‌ها در [`DECISIONS_AND_PERMISSIONS.md`](DECISIONS_AND_PERMISSIONS.md) و منابع فنی در [`SOURCE_INDEX.md`](SOURCE_INDEX.md) آمده است.
