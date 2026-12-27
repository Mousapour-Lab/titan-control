# مسائل شناخته‌شده و ریسک‌ها — TITAN Control

**برش زمانی:** ۲۰۲۶-۱۲-۲۶ Asia/Tehran
**Severity:** Critical = مانع انتشار/پذیرش یا خطر ایمنی؛ High = قابلیت/ادعای محصول غیرقابل‌اتکا؛ Medium = نگهداری/تجربه/coverage؛ Low = بهبود قابل‌تعویق. شدت‌ها اولویت پیشنهادی Agent هستند، نه severity اعلام‌شدهٔ مالک.

| ID | شدت | مسئله و وضعیت | شواهد | اثر/شرط بسته‌شدن |
|---|---|---|---|---|
| INC-001 | Critical / Open | [UNKNOWN] وضعیت انتساب مجوزی commit Workflow در PR #3 باید `OPEN / UNRESOLVED` باقی بماند. | Task Card صریحاً تعیین کرده؛ timeline شامل منع اولیه و استثنای محدود بعدی است. | هیچ attribution/رفع وضعیت بدون تأیید مالک و audit مستقیم. |
| GUI-001 | High / Open | [LIVE VERIFIED] آخرین GUI Probe بررسی‌شده capture نکرد؛ پنجره 1256×819 در desktop 1024×768 جا نشده، nav/capture skip. | run `51950410386`, manifest artifact `17913665936`; https://github.com/Mousapour-Lab/titan-control/actions/runs/51950410386 | پس از workflow اصلاح‌شده و run مجاز، Overview و Hardware واقعی، مستقل، کامل و قابل اعتبارسنجی شوند. |
| GUI-002 | High / Open | [LIVE VERIFIED] run قدیمی یک PNG واقعی Overview داشت اما تصویر بریده و Hardware ندارد؛ job failure است. | `51811143975`, artifact `17858658171`, PNG 1256×819, SHA-256 `d6bf...875f64` | screenshot نمی‌تواند acceptance/Hardware evidence باشد؛ geometry/cropping و دو صفحه اصلاح/اثبات شود. |
| GUI-003 | Medium / Open | [UNKNOWN] علت دقیق shell exit 1 در run قدیمی نامعلوم است؛ `query user`/`$LASTEXITCODE` فرضیه‌ای قوی است. | Manifest مقدار exit code native را ذخیره نمی‌کند؛ log فقط final exit 1؛ run جدید `query_user_exit_code=1` با active session | capture exit codeهای process مستقل، diagnostic non-gating و source-level test; هیچ نتیجهٔ قطعی تا شواهد run-specific. |
| GUI-004 | Medium / Open | [LIVE VERIFIED] Probe به mode `1600×1000` درخواست داد که runner رد کرد (`-2`) و mode واقعی را تغییر نداد. | manifest run `51950410386`, display 1024×768 | mode واقعی را در زمان اجرا enumerate/validate؛ mismatch را قبل از capture دلیل روشن بدهد؛ هیچ رزولوشن فرضی. |
| UI-001 | High / Open | [LIVE VERIFIED] ۹ صفحه از ۱۱ placeholder هستند: Gaming, Performance, Cooling & GPU, Network, Overlay, Recording, System, History, Settings. | `main.slint` خطوط حدود 545–636؛ placeholders | اسناد/مارکتینگ آن‌ها را Implemented معرفی نکنند؛ acceptance مستقل لازم است. |
| THEME-001 | High / Open | [LIVE VERIFIED] Theme Manager، انتخاب Theme در Settings، persistence TOML و fallback برای Theme نامعتبر وجود ندارد. | `main.slint`, `config.rs`; config fields فقط سه مورد غیر-theme | Theme state/config/test برای ۳ set و همهٔ صفحات؛ config backward compatible. |
| THEME-002 | Medium / Open | [LIVE VERIFIED] Cyberpunk و Rainbow Six Siege Tactical token set پیاده‌سازی نشده‌اند؛ ظاهر کنونی ثابت Vice City-inspired است. | Slint palette sections؛ missing selectors | theme screenshot matrix و licensing/design signoff; هیچ logo/artwork بدون حق استفاده. |
| TELE-001 | High / Open | [LIVE VERIFIED] بعضی telemetry صریحاً unsupported؛ CPU temperature/power، memory temperature، fan RPM. | Windows provider return `Unsupported`/equivalent | UI status label را حفظ کند؛ مقدار را صفر یا حدس نکند. |
| TELE-002 | High / Open | [UNKNOWN] هیچ hardware owner machine validation انجام نشده؛ CI به‌تنهایی صحت sensor values را اثبات نمی‌کند. | runهای CI build/test، نه hardware-in-loop | hardware matrix و source/readback comparison پیش از اعلام `Hardware-verified`. |
| DNS-001 | High / Planned | [LIVE VERIFIED] DNS discovery/catalog/benchmark در سورس موجود نیست؛ Network placeholder. | UI/provider tree روی SHA PR | provider list فقط source رسمی، endpoint verification و read-only benchmark؛ هیچ system resolver modification. |
| REC-001 | High / Planned | [LIVE VERIFIED] Recording Studio و خروجی ویدیویی واقعی/FFmpeg/NVENC اثبات نشده؛ Recording placeholder. | UI/tree review؛ هیچ media artifact/encoder test | playable file & decode/playback; pause/resume/error/low-disk/recovery; license/package decision. |
| GPU-001 | High / Planned | [LIVE VERIFIED] فقط NVML telemetry پایه موجود؛ driver version/BIOS/clocks/power/fan capabilities کامل نشده یا اثبات نشده‌اند. | `providers/windows.rs` lines 131–280 | API رسمی/driver capability matrix؛ Read-only; unavailable status. |
| BIOS-001 | High / Planned | [LIVE VERIFIED] board/BIOS identity از WMI موجود؛ Secure Boot/TPM/UEFI/memory speed/capacity fields اثبات نشده‌اند. | WMI `Win32_BaseBoard`, `Win32_BIOS` | API read-only source; unsupported values explicit; no BIOS/boot/firmware writes. |
| CI-001 | Medium / Open | [LIVE VERIFIED] GitHub Actions logs هشدار migration Node.js 20→24 را نشان دادند. | Windows CI logs `51950410517`/`51950415130` و run GUI | پایش updateهای action/runner؛ این هشدار علت failure Probe نیست. |
| CI-002 | Medium / Open | [LIVE VERIFIED] CI تست و Release build را انجام می‌دهد، اما آزمون visual GUI/Hardware در workflow Windows CI نیست. | `.github/workflows/windows-ci.yml` | CI-green جدا از GUI/HW Verified tag؛ GUI acceptance مستقل. |
| GIT-001 | Medium / Open | [LIVE VERIFIED] local working copy `/home/ubuntu/TITAN-Control` روی `e92aa2a...` است؛ `main` زنده روی `0011fc...`. | local `git status` و branch API | working copy قدیمی دست‌نخورده، reset یا sync نشد؛ branch docs-only جداگانه از `main` زنده ساخته شد. |
| GIT-002 | Medium / Open | [LIVE VERIFIED] PR #3 شامل تغییر Workflow، Windows CI و UI است؛ فقط آخرین commit Workflow-only است. | Pull request Files API و commit diff | اسناد دقیقاً scope PR را بنویسند؛ آن را «PR فقط workflow» معرفی نکنند. |
| LIC-001 | Critical / Open | [LIVE VERIFIED] Cargo metadata پروژه را `UNLICENSED` نشان می‌دهد؛ استفاده از نام/theme reference و artwork بررسی نهایی حقوقی نشده است. | Cargo manifests, source notes | قبل از Release مجوز کد و asset/source, attribution, trademark/design approval تعیین شود. |
| DOC-001 | Medium / Open | [UNKNOWN] سه canonical document که مالک گفت قبلاً ساخته شده‌اند، در جست‌وجوهای read-only گزارش‌شده پیدا نشدند. | local/Drive/checked branch search notes | اسناد فعلی را نسخهٔ جدید شواهددار بدانید؛ ادعای بازیابی/تحویل قبلی نکنید. |
| DRIVE-001 | Medium / Resolved | [LIVE VERIFIED] آرشیو مرکزی و ۹ زیرپوشه موجودند؛ هفت سند نسخه‌دار نهایی و manifest مکمل checksum با Drive API تأیید شدند. Metadata شامل ID/name/parent/webViewLink/MIME/size/MD5 است؛ SHA-256 محلی در manifest آمده و با فایل‌های محلی قابل تطبیق است. | Drive archive ID `1LHqxeBrKLaRtAeYtz8wBDe7uWzP-uUty`; manifest نهایی و لینک‌ها در `SOURCE_INDEX.md`. | شرط بسته‌شدن برآورده شد؛ نسخه‌های قبلی حفظ شدند و هیچ فایل قبلی حذف/overwrite نشد.
| RELEASE-001 | High / Open | [LIVE VERIFIED] Releases API در snapshot خالی بود؛ artifactهای CI با GitHub Release یکی نیستند. | Releases API؛ CI artifact IDs | هر ادعای Release فقط پس از GitHub Release creation مجاز/تأییدشده؛ این مأموریت Release نمی‌سازد. |
| DATA-001 | Medium / Open | [LIVE VERIFIED] Telemetry model status-aware است ولی صفحهٔ static/placeholder می‌تواند برچسب UI اشتباه داشته باشد. | `telemetry.rs` statuses + `main.slint` | UI mapping Valid/Stale/Unsupported/Unavailable/Error؛ tests for no false zero. |
| SEC-001 | High / Open | [OWNER CONFIRMED] DNS/GPU/BIOS future implementations must remain read-only; control/writes خارج از scope‌اند. | requirements user | security tests/search for forbidden write paths; مجوز جداگانه و explicit قبل از هر حالت write. |

## ریسک‌های وابستگی/محیط

- [UNKNOWN] GitHub-hosted Windows runner یک نشست GUI و resolution قابل‌اتکا در تمام اجراها تضمین نمی‌کند؛ دو run بررسی‌شده رفتار متفاوت geometry/capture نشان داده‌اند.
- [ASSISTANT RECOMMENDATION] Self-hosted runner فقط به‌صورت VM اختصاصی/ایزوله، بدون secrets/production access، با trigger محدود و image reset شده بررسی شود؛ اجرای روی PC اصلی مالک پیش‌فرض نباشد.
- [UNKNOWN] Probe resize ممکن است window frame را عوض کند بدون re-layout؛ Slint API و current min-size باید با آزمایش مجاز اثبات شود؛ طراحی محصول نباید دائمی دستکاری شود.
- [UNKNOWN] DNS latency تابع شبکه/ISP/region/cache/time است؛ نتیجه رتبه‌بندی جهانی یا پایدار نیست.
- [UNKNOWN] NVENC، fan/clock/power و WMI/SMBIOS fields وابسته به vendor, driver, permissions, Windows edition و BIOS هستند.
- [UNKNOWN] Screen capture حساسیت حریم خصوصی دارد؛ window/display selection، consent و مسیر/retention خروجی باید قبل از feature نهایی مشخص شوند.

## محدودیت اقدام در این مأموریت

[OWNER CONFIRMED] این سند گزارش و backlog را ثبت می‌کند، اما fix اجرا نمی‌کند. هیچ کد، workflow، runner، secret، CI یا Probe تغییر/اجرا نشده؛ هیچ issue/PR موجود تغییر نکرده و هیچ merge انجام نشده است.

## منابع

منابع و فایل‌های زنده در [`SOURCE_INDEX.md`](SOURCE_INDEX.md)، ریشهٔ claimها در [`EVIDENCE_AND_LIMITATIONS.md`](EVIDENCE_AND_LIMITATIONS.md)، chronology در [`PROJECT_HISTORY.md`](PROJECT_HISTORY.md) است.
