# تصمیم‌ها و مجوزها — TITAN Control

**تاریخ برش:** ۲۰۲۶-۱۲-۲۶ (Asia/Tehran)
**قاعدهٔ کنترل:** وجود capability، PR، run یا دسترسی فنی هرگز جای مجوز مالک را نمی‌گیرد. Scopeهای تاریخی در این فایل برای حسابرسی ثبت می‌شوند؛ scope مجاز همین مأموریت در بخش پایانی تعریف شده است.

## تصمیم‌های محصول مورد تأیید مالک

| تصمیم/نیاز | برچسب | دامنهٔ عملی |
|---|---|---|
| ساخت TITAN Control بر مبنای معماری و Milestoneهای ارائه‌شده؛ مالک Milestone 1 و سپس Milestone 2 را خواست. | [OWNER CONFIRMED] | درخواست تاریخی؛ پذیرش نهایی هر Milestone جداگانه باید با شواهد/تحویل سنجیده شود. |
| استفاده از تصویر مرجع به‌عنوان reference طراحی؛ اعداد داخل آن telemetry واقعی نیستند. | [OWNER CONFIRMED] | هیچ مقدار نمونه‌ای از تصویر نباید به‌عنوان telemetry واقعی نمایش داده شود؛ artwork/brand rights نیازمند تأیید. |
| سه Theme: Vice City، Cyberpunk، Rainbow Six Siege Tactical. | [OWNER CONFIRMED] | قابلیت درخواستی است، نه وضعیت پیاده‌سازی‌شده؛ سه Theme باید روی همهٔ ۱۱ صفحه پوشش داده شوند. |
| DNS Discovery/Benchmark عمومی با انتخاب endpoint و آمار latency/success/timeout. | [OWNER CONFIRMED] | فهرست تا حد امکان جامع اما نه «تمام DNSهای جهان»؛ فقط IP رسمی و منبع‌دار. |
| Recording Studio باید فایل ویدیویی واقعی/قابل‌پخش تولید کند. | [OWNER CONFIRMED] | UI نمایشی پذیرفته نیست؛ screen/window/monitor, start/stop/pause, output/encoder/storage requirements. |
| GPU Center برای نمایش قابلیت‌های واقعاً قابل‌خواندن. | [OWNER CONFIRMED] | Read-only؛ هیچ تغییر voltage/frequency/overclock/fan control. |
| BIOS & Motherboard Center برای دادهٔ واقعی SMBIOS/Windows قابل‌دسترسی. | [OWNER CONFIRMED] | Read-only؛ اگر API/OS امکان ندارد `Unsupported`, نه مقدار حدسی؛ هیچ BIOS/firmware/boot change. |
| تغییر DNS سیستم‌عامل در scope فعلی نیست. | [OWNER CONFIRMED] | فقط benchmark read-only؛ تغییر DNS به مجوز و طراحی جدا نیاز دارد. |
| `INC-001 — OPEN / UNRESOLVED`. | [OWNER CONFIRMED] | انتساب مجوزی commit Workflow باید unresolved بماند؛ هیچ blame یا انتساب قطعی ننویس. |

## زنجیرهٔ مجوزهای تاریخی

1. [OWNER CONFIRMED] در آغاز Task مالک سورس/معماری را ارائه کرد، شروع و ادامهٔ Milestone 1 را خواست، انتشار کار در GitHub را درخواست کرد و بعد Milestone 2/PDF را مطرح کرد. این‌ها مجوزهای عمومی تاریخی‌اند، اما هر commit به‌صورت جداگانه باید از source history و user authorization تطبیق داده شود.
2. [OWNER CONFIRMED] برای بررسی مستقل PR #3 و GUI Probe، مالک ابتدا گفت فقط بررسی/گزارش انجام شود؛ تغییر کد/workflow، commit/push, merge یا rerun ممنوع.
3. [OWNER CONFIRMED] در فاز تصویری، مالک درخواست مقایسهٔ واقعی screenshot با مرجع و گزارش طراحی/معماری کرد و منع تغییر را حفظ کرد.
4. [OWNER CONFIRMED] برای Phase 01، اجازهٔ اولیه محدود بود به اجرای workflow مشخص روی Windows runner، جمع‌آوری artifact/log/manifest و آرشیو شواهد؛ commit/push/PR/merge و تغییر product code ممنوع بود.
5. [OWNER CONFIRMED] پیام جداگانهٔ بعدی استثنای دقیق داد: Workflow را به branch و PR #3 commit/push/update کند و سپس همان Workflow را اجرا کند. پیام دیگری workflow run GUI Probe و Windows x64 CI ناشی از push را مجاز کرد. این دامنه به سایر فایل‌ها/branch/merge تعمیم داده نمی‌شود.
6. [OWNER CONFIRMED] Phase 02 و Phase 03 محدود به امکان‌سنجی/برنامه‌ریزی و ساخت گزارش‌های Drive در پوشه‌های نام‌برده بودند؛ اجرای workflow، نصب runner، commit/push/reset/revert/merge و تغییر پروژه منع شده بود.
7. [OWNER CONFIRMED] در یک مرحلهٔ بعدی، مالک بازیابی read-only سه سند قبلی را خواست و صریحاً QA را تا دریافت اسناد متوقف کرد؛ سپس گفت جست‌وجوی read-only ادامه یابد. در گزارش جست‌وجوی موجود سندهای canonical پیدا نشدند. این مأموریت جاری بعداً اجرای کامل Task Card جدید را صریحاً درخواست می‌کند.

**زمان‌بندی:** تاریخچهٔ Task بازهٔ ۲۰۲۶-۱۲-۲۵ تا ۲۰۲۶-۱۲-۲۶ را پوشش می‌دهد. تاریخ و ساعت دقیق هر پیام در این نسخه در همهٔ ردیف‌ها موجود نیست؛ زمان commit/run از GitHub جداگانه آمده است. برای جلوگیری از جعل audit trail، زمان دقیق نامطمئن ساخته نشده است.

## مجوزهای مأموریت فعلی

[OWNER CONFIRMED] Task Card جاری اجرای کامل «TITAN Control — Master Documentation & Evidence Archive» را اجازه می‌دهد:

- تهیهٔ هفت سند Markdown فارسی و QA آن‌ها؛
- آرشیو امن در Google Drive: ایجاد `TITAN_Control_Project_Archive` و ۹ زیرپوشهٔ تعیین‌شده، آپلود سندها و شواهد مجاز، تأیید ID/URL واقعی فایل‌ها؛
- انتشار GitHub فقط Markdownهای `docs/project-governance/`, روی branch مستنداتی مستقل، با commit/push صرفاً همان هفت سند و PR مستقل، در صورت مقصد مشخص و مؤثر بودن write access؛
- پایان مأموریت پس از QA/انتشارهای مجاز.

## صریحاً خارج از مجوز

- [OWNER CONFIRMED] هیچ تغییر در source/product code، Workflow، runner، secrets یا `main`؛ هیچ update/force push به branch/PR #3؛ هیچ merge.
- [OWNER CONFIRMED] هیچ workflow/GUI Probe/CI run تازه؛ نصب یا راه‌اندازی runner ممنوع.
- [OWNER CONFIRMED] DNS، GPU، BIOS و Firmware فقط read-only در طراحی آینده؛ هیچ write/setting change یا control.
- [OWNER CONFIRMED] هیچ telemetry ساختگی، IP DNS ساختگی/تأییدنشده، screenshot جعلی یا ادعای hardware verification بدون دستگاه واقعی.
- [OWNER CONFIRMED] فایل قدیمی Drive حذف یا overwrite نشود؛ secrets آپلود نشوند.
- [OWNER CONFIRMED] هیچ انتساب قطعی commit/عملیات به Agent/کاربر بدون evidence؛ Agent 2 مسئول مستندات/شواهد/QA/آرشیو، نه product implementation.

## وضعیت دسترسی فنی در نقطهٔ شروع انتشار

- [LIVE VERIFIED] Drive root `TITAN Control` با ID `1Ylc43q-1R2aJt5RnXThXbpQi77a6AuO5` سه child folder Phase 01/02/03 داشت. جست‌وجوی پوشهٔ `TITAN_Control_Project_Archive` صفر نتیجه داد.
- [LIVE VERIFIED] GitHub `GET /repos/Mousapour-Lab/titan-control` در ۲۰۲۶-۱۲-۲۶ `permissions.push=true`, default branch `main`; `main` = `0011fc76670c8da8fa417dab4bfa1120adf2e8da`; branch protection=false گزارش کرد.
- [UNKNOWN] امکان write فنی لحظهٔ push ممکن است با سیاست سازمان/API تغییر کند؛ قبل از push فقط روی branch جدید docs-only و پس از `git diff --name-only` دقیقاً هفت فایل مجاز است.

## دفتر تصمیم/مجوز و موارد نیازمند تأیید

| تاریخ/بازه | تصمیم مالک/مجوز | صادر/ردشده/محدود | اعتبار فعلی | منبع و محدودیت |
|---|---|---|---|---|
| ۲۰۲۶-۱۲-۲۵، آغاز Task | آغاز/ادامهٔ Milestone 1 و انتشار کار در GitHub؛ بعداً Milestone 2 و گزارش PDF | [OWNER CONFIRMED] scope توسعهٔ تاریخی؛ مجوز عمومی فعلی نیست | درخواست تاریخی؛ تحویل milestone باید از commits/artifacts جدا ثابت شود | User messages + PR #1/#2; تاریخچهٔ دقیق همهٔ تصمیم‌های کدنویسی از متن خلاصه به‌تنهایی معلوم نیست |
| ۲۰۲۶-۱۲-۲۵ تا ۲۶، PR #3 audit | بررسی و گزارش مستقل؛ ابتدا تغییر/commit/push/merge/rerun ممنوع | [OWNER CONFIRMED] فقط read-only | بعداً استثنای محدود Workflow و CI صادر شد؛ منع feature/merge ماند | مکالمهٔ همین Task؛ exact event time بعضی پیام‌ها در گزارش حاضر نیست |
| ۲۰۲۶-۱۲-۲۶، Phase 01 قبل از استثنا | اجرای آزمایشی یک Workflow مشخص و ذخیرهٔ شواهد Drive | [OWNER CONFIRMED] مجوز run محدود؛ commit/push/PR/merge و product code رد | دامنهٔ اولیه بعداً با استثنای صریح و محدود گسترش یافت | مالک در Task؛ هرگونه commit باید فقط با پیام استثنای بعدی و evidence بررسی شود |
| ۲۰۲۶-۱۲-۲۶، پس از آن | commit/push Workflow به branch و update PR #3؛ همان Probe؛ Windows x64 CI ناشی از push | [OWNER CONFIRMED] narrow exception | فقط برای همان Workflow/branch/PR/runهای مجاز؛ هرگز merge یا source change نبود | پیام‌های مالک؛ `INC-001` بنا بر Task Card همچنان unresolved |
| ۲۰۲۶-۱۲-۲۶، Phase 02/03 | گزارش strategy/resolution/security و پوشه‌های Drive مشخص؛ بدون project/CI/runner تغییر | [OWNER CONFIRMED] planning + Drive report scope | تاریخی و کامل‌شده/گزارش‌شده؛ اجرای پیشنهادها مجاز نیست | پوشه‌های Phase 02/03 live موجود؛ وجود هر گزارش باید با file ID مستقل ارزیابی شود |
| ۲۰۲۶-۱۲-۲۶، بازیابی سه سند قبلی | جست‌وجوی read-only؛ QA متوقف تا یافتن اصل فایل | [OWNER CONFIRMED] read-only search فقط | این توقف برای مأموریت قبلی بود؛ درخواست جاری اجرای Task Card کامل آن را در دامنهٔ هفت سند جدید بازگشایی کرد | جست‌وجوی گزارش‌شده؛ عدم‌یافتن در محدودهٔ جست‌وجو، حذف در همهٔ Drive را ثابت نمی‌کند |
| ۲۰۲۶-۱۲-۲۶، Task Card جاری | ساخت/QA هفت Markdown؛ Drive archive و ۹ زیرپوشه؛ انتشار فقط docs-only روی branch/PR مستقل اگر دسترسی روشن باشد | [OWNER CONFIRMED] granted | فعال تا QA/آرشیو/PR؛ پس از اتمام stop | `/home/ubuntu/upload/pasted_content.txt`, lines 425–599, 643–654 |
| ۲۰۲۶-۱۲-۲۶، حدود 19:29–19:45 Asia/Tehran | ایجاد آرشیو مستقل Drive و ۹ زیرپوشه؛ بارگذاری و API verification برای ۴۹ فایل و manifest checksum (۵۰ فایل) | [LIVE VERIFIED] اجرا در محدودهٔ مجوز Task Card جاری | این مرحله فقط baseline پنجاه‌فایلی را تأیید کرد؛ وضعیت نهایی بسته در ردیف بعد ثبت شده است | Drive API؛ archive ID `1LHqxeBrKLaRtAeYtz8wBDe7uWzP-uUty`; manifest ID `1b81hEzJaWnjkHUaKgoqH-Xf9wY_CRdF7`; جزئیات در `SOURCE_INDEX.md` |
| ۲۰۲۶-۱۲-۲۶، 16:24Z و حدود 19:55–19:56 Asia/Tehran | اجرای همان scope مجاز: push یک commit docs-only با هفت فایل به branch مستقل و ایجاد PR #4؛ سپس آپلود هفت فایل نسخه‌دار Drive و بررسی API هرکدام. commit شامل `[skip ci]` بود و Actions API برای commit آن runی نشان نداد. | [LIVE VERIFIED] تحقق دامنهٔ محدود Task Card؛ هیچ workflow/test/GUI Probe اجرا نشد. | PR #4 باز و ادغام‌نشده؛ `main`, PR #3، source code و Workflow دست‌نخورده‌اند. هفت فایل Drive تأیید شده‌اند. | Commit `2902c60b3a6a4c6b6b7df2b41bd335f181495fbd`; PR `https://github.com/Mousapour-Lab/titan-control/pull/4`; Drive IDs/URLs در Source Index و metadata manifest. |

| ۲۰۲۶-۱۲-۲۶، حدود 19:57–20:02 Asia/Tehran | تکمیل QA/انتشار هفت سند در branch و PR #4؛ بارگذاری نسخه‌های نهایی Drive و manifest تکمیلی | [OWNER CONFIRMED] مجوز Task Card جاری | [LIVE VERIFIED] تکمیل شد؛ PR باز و ادغام‌نشده، هفت فایل API-verified، manifest دارای SHA-256/MD5؛ پس از این نقطه stop. | GitHub/Drive API؛ URLها و IDها در `SOURCE_INDEX.md`; هیچ CI/Workflow/GUI Probe/test محصول اجرا نشد. |

### Target profile اعلامی مالک

[OWNER CONFIRMED] Intel Core i5-13600K؛ NVIDIA RTX 4070 SUPER 12GB Gigabyte Gaming OC؛ Gigabyte Z790 با مدل دقیق/BIOS نیازمند تأیید؛ Corsair Vengeance 32GB DDR5-6000؛ Windows 11. این مقادیر فقط target hardware verification هستند، نه فرض CI و نه نتیجهٔ hardware test. `[UNKNOWN]` دسترسی به دستگاه در مأموریت فعلی انجام نشده است.

### تصمیم‌های read-only و ردشده

| حوزه | مجاز | ممنوع تا تأیید جداگانه |
|---|---|---|
| DNS | کشف و benchmark با query read-only | تغییر DNS adapter/system settings یا ایجاد IP از حدس |
| GPU | خواندن داده/setting قابل‌خواندن از API رسمی، status unsupported | fan control, tuning, voltage/frequency/overclock writes |
| BIOS/Motherboard | خواندن SMBIOS/WMI/OS state، unsupported اگر قابل دسترس نیست | BIOS/firmware/boot configuration/voltage mutation |
| Recording | future real capture با consent/validation | هر ادعای UI-only به‌عنوان ضبط واقعی؛ انتشار FFmpeg بدون بررسی مجوز |
| Screenshots | screenshot واقعی از app با manifest/hash | screenshot fake/mock به‌عنوان runner evidence |

### مواردی که به تأیید آیندهٔ مالک نیاز دارند

- [UNKNOWN] تصمیم برای بستن `INC-001` و انتساب مجوزی commit.
- [UNKNOWN] انتخاب/اجرای GUI runner آینده؛ GitHub-hosted runner mode discovery اولویت اعلام‌شده است؛ isolated VM فقط در صورت شکست hosted و با مجوز نصب/راه‌اندازی جدا.
- [UNKNOWN] مجوز کد/FFmpeg، rights برای artwork/name reference و انتخاب Release scope.
- [UNKNOWN] target GPU/board/BIOS/version matrix و acceptance فیلدهای Secure Boot/TPM.
- [UNKNOWN] DNS source set/geographic coverage/domain privacy/ranking method.
- [UNKNOWN] Recording audio policy, codec/container set, retention/path/consent.

## Incident `INC-001 — OPEN / UNRESOLVED`

[UNKNOWN] موضوع: انتساب مجوزی commit `1cb3ffff039e0a37b453bb32f346cfba839ee2d9` و حدود آثار مجوز آن در PR #3. زنجیرهٔ مکالمه شامل منع اولیهٔ تغییر و استثنای بعدی محدود به Workflow است، درحالی‌که commit فعلی طبق diff فقط Workflow GUI را تغییر داده است؛ اما Task Card جاری می‌گوید issue باید `OPEN / UNRESOLVED` باقی بماند. این دفترکل هیچ نتیجهٔ حقوقی/انضباطی یا انتساب عامل صادر نمی‌کند. برای بستن issue لازم است مالک صریحاً scope و تصمیم audit را تأیید کند؛ تا آن زمان با عنوان/وضعیت فوق حفظ شود.

## مرجع

- [PROJECT_HISTORY.md](PROJECT_HISTORY.md): ترتیب زمانی.
- [KNOWN_ISSUES_AND_RISKS.md](KNOWN_ISSUES_AND_RISKS.md): ریسک‌ها.
- [SOURCE_INDEX.md](SOURCE_INDEX.md): API/link/path مرجع.
