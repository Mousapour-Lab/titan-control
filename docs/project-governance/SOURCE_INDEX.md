# نمایهٔ منابع — TITAN Control

**تاریخ مشاهده:** ۲۰۲۶-۱۲-۲۶، Asia/Tehran.
**توجه:** URL/IDهای GitHub و Drive به منبع مستقیم می‌روند؛ artifactهای Actions محدودیت expiration دارند. مسیرهای `/tmp` و `/home/ubuntu` محلی/جلسه‌ای‌اند و لینک عمومی نیستند.

## ۱) GitHub و وضعیت مخزن

| منبع | نوع | دادهٔ مرتبط |
|---|---|---|
| https://github.com/Mousapour-Lab/titan-control | [LIVE VERIFIED] Repository | سورس اصلی TITAN Control |
| https://github.com/Mousapour-Lab/titan-control/pull/3 | [LIVE VERIFIED] PR #3 | branch `arena/ec306f22-titan-control`, head `1cb3ffff039e0a37b453bb32f346cfba839ee2d9`, base زنده `main` `0011fc76670c8da8fa417dab4bfa1120adf2e8da`, state open/non-draft/unmerged در لحظهٔ مشاهده |
| https://github.com/Mousapour-Lab/titan-control/commit/1cb3ffff039e0a37b453bb32f346cfba839ee2d9 | [LIVE VERIFIED] Commit | آخرین commit PR #3؛ تغییر Workflow GUI |
| https://github.com/Mousapour-Lab/titan-control/commit/39db8232a664b3d95f6afdd2b03c56d0a8868cf8 | [LIVE VERIFIED] Commit | Commit اول PR #3 |
| https://github.com/Mousapour-Lab/titan-control/commit/1b55368e5846a3cd97d6ceaca814435426677929 | [LIVE VERIFIED] Commit | Commit دوم PR #3 |
| https://github.com/Mousapour-Lab/titan-control/commit/e71bb6f38391cf2bf85f490d645d760723b724a0 | [LIVE VERIFIED] Commit | Commit سوم PR #3، GUI probe اولیه |

### فایل‌های کد مرجع در SHA `1cb3ffff...`

| مسیر/لینک | چه چیزی را پشتیبانی می‌کند |
|---|---|
| [`.github/workflows/windows-ci.yml`](https://github.com/Mousapour-Lab/titan-control/blob/1cb3ffff039e0a37b453bb32f346cfba839ee2d9/.github/workflows/windows-ci.yml) | format/check/test/Release build/artifact upload flow |
| [`.github/workflows/windows-screenshots.yml`](https://github.com/Mousapour-Lab/titan-control/blob/1cb3ffff039e0a37b453bb32f346cfba839ee2d9/.github/workflows/windows-screenshots.yml) | GUI Probe و manifest contract |
| [`apps/titan-desktop/ui/main.slint`](https://github.com/Mousapour-Lab/titan-control/blob/1cb3ffff039e0a37b453bb32f346cfba839ee2d9/apps/titan-desktop/ui/main.slint) | palette/layout، Overview/Hardware و placeholderها |
| [`apps/titan-desktop/src/state.rs`](https://github.com/Mousapour-Lab/titan-control/blob/1cb3ffff039e0a37b453bb32f346cfba839ee2d9/apps/titan-desktop/src/state.rs) | ۱۱ page IDs/titles و navigation tests |
| [`apps/titan-desktop/src/config.rs`](https://github.com/Mousapour-Lab/titan-control/blob/1cb3ffff039e0a37b453bb32f346cfba839ee2d9/apps/titan-desktop/src/config.rs) | TOML fields/default/read/write/tests |
| [`apps/titan-desktop/src/main.rs`](https://github.com/Mousapour-Lab/titan-control/blob/1cb3ffff039e0a37b453bb32f346cfba839ee2d9/apps/titan-desktop/src/main.rs) | app startup, settings load, navigation and sampling/event loop |
| [`apps/titan-desktop/src/provider.rs`](https://github.com/Mousapour-Lab/titan-control/blob/1cb3ffff039e0a37b453bb32f346cfba839ee2d9/apps/titan-desktop/src/provider.rs) | provider abstraction/platform availability |
| [`apps/titan-desktop/src/providers/windows.rs`](https://github.com/Mousapour-Lab/titan-control/blob/1cb3ffff039e0a37b453bb32f346cfba839ee2d9/apps/titan-desktop/src/providers/windows.rs) | Windows API, WMI and NVML read paths and unsupported statuses |
| [`apps/titan-desktop/src/telemetry.rs`](https://github.com/Mousapour-Lab/titan-control/blob/1cb3ffff039e0a37b453bb32f346cfba839ee2d9/apps/titan-desktop/src/telemetry.rs) | Valid/Stale/Unsupported/Unavailable/Error types and unit tests |
| [`apps/titan-desktop/src/scheduler.rs`](https://github.com/Mousapour-Lab/titan-control/blob/1cb3ffff039e0a37b453bb32f346cfba839ee2d9/apps/titan-desktop/src/scheduler.rs) | sampling cadence, bounded channel, shutdown/panic handling/tests |
| [`README.md`](https://github.com/Mousapour-Lab/titan-control/blob/1cb3ffff039e0a37b453bb32f346cfba839ee2d9/README.md) | repository description; must not overstate runtime/CI/hardware status |
| [`docs/ARCHITECTURE.md`](https://github.com/Mousapour-Lab/titan-control/blob/1cb3ffff039e0a37b453bb32f346cfba839ee2d9/docs/ARCHITECTURE.md), [`docs/HARDWARE_SUPPORT.md`](https://github.com/Mousapour-Lab/titan-control/blob/1cb3ffff039e0a37b453bb32f346cfba839ee2d9/docs/HARDWARE_SUPPORT.md), [`docs/VERIFICATION.md`](https://github.com/Mousapour-Lab/titan-control/blob/1cb3ffff039e0a37b453bb32f346cfba839ee2d9/docs/VERIFICATION.md) | existing project docs; versioned snapshot only |

### PRهای merged و PR باز — فهرست فایل

- [LIVE VERIFIED] PR #1 `https://github.com/Mousapour-Lab/titan-control/pull/1`, merged `2026-12-25T12:47:42Z`, head `9fe1d5b6d44420f8088f6176958fde3ee5213319`; 13 files: `.github/workflows/windows-ci.yml`, `README.md`, `apps/titan-desktop/src/main.rs`, `scheduler.rs`, `telemetry.rs`, `ui/main.slint`, ADR 0001/0002/0003, `docs/ARCHITECTURE.md`, `docs/HARDWARE_SUPPORT.md`, `docs/RESOURCE_BUDGET.md`, `docs/VERIFICATION.md`.
- [LIVE VERIFIED] PR #1 commit SHAs: `9feb11ef3d8b6a60e3a959c18bb777854a731e68`, `f959e0fbb752f1067a7b8d48af8f2570182acd02`, `c6589515fda2390b1d2db4c01ae466ce8f17a8d9`, `1c7fb51e2865d5f095d097b7e6a945f501d90379`, `0bd07f34b995c1b692378b6bfe1a233d832a8a02`, `ac20545a8a9ce48af7bea8044a331f56549e8757`, `14baf9da3ce97139aab08c4b670f62b918abeea9`, `9fe1d5b6d44420f8088f6176958fde3ee5213319`. Commit messages contain bot co-author trailers; metadata does not prove authorization or individual accountability.
- [LIVE VERIFIED] PR #2 `https://github.com/Mousapour-Lab/titan-control/pull/2`, merged `2026-12-25T14:39:01Z`, head `8ab7fe6be506ad18ee408885b45ba05521f06fc2`; files `.github/workflows/windows-ci.yml` and `apps/titan-desktop/src/main.rs`; commits `07b8b895c6e7b4033bba2256263bebd53d340417`, `8ab7fe6be506ad18ee408885b45ba05521f06fc2`.
- [LIVE VERIFIED] PR #3 `https://github.com/Mousapour-Lab/titan-control/pull/3`, four commits: `39db8232a664b3d95f6afdd2b03c56d0a8868cf8`, `1b55368e5846a3cd97d6ceaca814435426677929`, `e71bb6f38391cf2bf85f490d645d760723b724a0`, `1cb3ffff039e0a37b453bb32f346cfba839ee2d9`; three changed files are listed above.

### Branches مشاهده‌شده

| Branch | SHA در زمان بررسی | وضعیت |
|---|---|---|
| `main` | `0011fc76670c8da8fa417dab4bfa1120adf2e8da` | default branch |
| `arena/ec306f22-titan-control` | `1cb3ffff039e0a37b453bb32f346cfba839ee2d9` | PR #3 head |
| `arena/85f915c8-titan-control` | `8ab7fe6be506ad18ee408885b45ba05521f06fc2` | PR #2 head historic branch |
| `arena/3802772c-titan-control` | `e670267745e97ad1d62f3b1820f6f7bd0537c39f` | live branch ref; PR #1 head was `9fe1d5b...` |

## ۲) GitHub Actions runs و artifacts

| مورد | لینک/شناسه | نتیجه و محدودیت |
|---|---|---|
| Windows CI push, commit اول PR #3 (`39db823...`) | https://github.com/Mousapour-Lab/titan-control/actions/runs/51803579259 | [LIVE VERIFIED] success; SHA `39db823...` |
| Windows CI pull_request, commit اول PR #3 (`39db823...`) | https://github.com/Mousapour-Lab/titan-control/actions/runs/51803598387 | [LIVE VERIFIED] success; SHA `39db823...` |
| Windows CI push, commit دوم PR #3 (`1b55368...`) | https://github.com/Mousapour-Lab/titan-control/actions/runs/51806125807 | [LIVE VERIFIED] success; SHA `1b55368...` |
| Windows CI pull_request, commit دوم PR #3 (`1b55368...`) | https://github.com/Mousapour-Lab/titan-control/actions/runs/51806131788 | [LIVE VERIFIED] success; SHA `1b55368...` |
| Windows CI push, commit سوم PR #3 (`e71bb6f...`) | https://github.com/Mousapour-Lab/titan-control/actions/runs/51811143898 | [LIVE VERIFIED] success; SHA `e71bb6f...`; distinct from GUI Probe |
| Windows CI pull_request, commit سوم PR #3 (`e71bb6f...`) | https://github.com/Mousapour-Lab/titan-control/actions/runs/51811151193 | [LIVE VERIFIED] success; SHA `e71bb6f...`; distinct from GUI Probe |
| GUI Probe قدیمی | https://github.com/Mousapour-Lab/titan-control/actions/runs/51811143975; artifact `17858658171` | [LIVE VERIFIED] Workflow failure؛ PNG Overview بریده؛ artifact: https://github.com/Mousapour-Lab/titan-control/actions/runs/51811143975/artifacts/17858658171 |
| GUI Probe جدیدتر | https://github.com/Mousapour-Lab/titan-control/actions/runs/51950410386; artifact `17913665936` | [LIVE VERIFIED] failure geometry؛ no PNG؛ artifact در Actions |
| Windows CI push | https://github.com/Mousapour-Lab/titan-control/actions/runs/51950410517 | [LIVE VERIFIED] success؛ ۲۱ tests passed؛ release artifact `17913371756` |
| Windows CI pull request | https://github.com/Mousapour-Lab/titan-control/actions/runs/51950415130 | [LIVE VERIFIED] success؛ ۲۱ tests passed؛ release artifact `17912989556` |
| Release artifact (push) | https://github.com/Mousapour-Lab/titan-control/actions/runs/51950410517/artifacts/17913371756 | Windows x64 artifact; size 6,767,232 bytes; executable SHA-256 `B7DF7F88E23AD8F9BD89724E5CB2A909C175C2ED0BB28598C57507501E314A67`; retention 7 days at observed upload |
| Release artifact (PR) | https://github.com/Mousapour-Lab/titan-control/actions/runs/51950415130/artifacts/17912989556 | Windows x64 artifact; size 6,767,233 bytes; executable SHA-256 `0FF9851D91F40419EC39DFACDC249B3087E6D191B743462FCCE91D404E881CAF`; retention 7 days at observed upload |

### Workflow links و سطح اجرا

- [LIVE VERIFIED] Windows x64 CI runهای فوق روی `.github/workflows/windows-ci.yml` اجرا شدند؛ format, check, test, release build و artifact upload در scope این workflow.
- [LIVE VERIFIED] GUI runs `51811143975` و `51950410386` از `.github/workflows/windows-screenshots.yml` هستند؛ هردو failure، با تفاوت evidence/capture که در EVIDENCE_AND_LIMITATIONS آمده است.
- [LIVE VERIFIED] runهای GitHub Actions آزمون source/runtime همان SHA هستند؛ هیچ‌یک Release رسمی GitHub یا hardware verification target نیستند.

## ۳) Artifactهای محلی بازرسی‌شده

| مسیر محلی | شرح |
|---|---|
| `/tmp/titan-doc-archive/evidence/run-51811143975/titan-windows-gui-probe/probe-manifest.json` | [LIVE VERIFIED] manifest واقعی run قدیمی؛ 1710 bytes؛ SHA-256 `a1369ae059621b64700b30c50520285523600fec4dbd021c200e09cb3c532a15` |
| `/tmp/titan-doc-archive/evidence/run-51811143975/titan-windows-gui-probe/app-stderr.log` | [LIVE VERIFIED] 662 bytes؛ startup/config/event-loop INFO؛ no ERROR line |
| `/tmp/titan-doc-archive/evidence/run-51811143975/titan-windows-gui-probe/probe-window.png` | [LIVE VERIFIED] 1256×819 RGBA; SHA-256 `d6bf8581e1699fd9eba298acc43cc56f79d2bd6369d145cce5ecf1c10b875f64`; Overview only and clipped |
| `/tmp/titan-doc-archive/evidence/run-51950410386/titan-windows-gui-probe/probe-manifest.json` | [LIVE VERIFIED] manifest run جدیدتر؛ 6054 bytes؛ SHA-256 `e7c96ca485c763ed573e6ca642632c580bb3317a82af3291537bcb58a7a38abb`; geometry fail, no PNG |
| `/tmp/titan-doc-archive/evidence/run-51950410386/titan-windows-gui-probe/app-stderr.log` | [LIVE VERIFIED] 662 bytes؛ normal startup/shutdown INFO؛ no app error line |
| `/tmp/titan-doc-archive/evidence/logs/` | full log files for both GUI and both CI runs |
| `/tmp/titan-doc-archive/research/live-github-and-code.md` | live API/source notes for this audit |
| `/tmp/titan-doc-archive/research/history-ci-addendum.md` | history, CI and probe addendum |
| `/tmp/titan-doc-archive/research/source-evidence-notes.md`, `source-evidence-addendum.md` | historical source and Drive notes |
| `/tmp/titan-doc-archive/repo` | clean detached clone at `1cb3ffff...`; for source inspection/possible docs-only branch |
| `/home/ubuntu/TITAN-Control` | older clean working copy at `e92aa2a...`; intentionally not reset/synced |

## ۴) Drive

| منبع | ID / URL | وضعیت در زمان مشاهده |
|---|---|---|
| Root `TITAN Control` | `1Ylc43q-1R2aJt5RnXThXbpQi77a6AuO5`; https://drive.google.com/drive/folders/1Ylc43q-1R2aJt5RnXThXbpQi77a6AuO5 | [LIVE VERIFIED] موجود |
| Phase 01 | `14n9Ohi2XHvAHwnZSM4y0NYS-Fp8JgUkC`; https://drive.google.com/drive/folders/14n9Ohi2XHvAHwnZSM4y0NYS-Fp8JgUkC | [LIVE VERIFIED] موجود |
| Phase 02 | `1W7f_xi_JgHJYeEXDVN6ZVPXSiFqzNmHB`; https://drive.google.com/drive/folders/1W7f_xi_JgHJYeEXDVN6ZVPXSiFqzNmHB | [LIVE VERIFIED] موجود |
| Phase 03 | `1tMM54cpgCtloizYT_DzfI0UHT5SV1tvN`; https://drive.google.com/drive/folders/1tMM54cpgCtloizYT_DzfI0UHT5SV1tvN | [LIVE VERIFIED] موجود |
| آرشیو جاری `TITAN_Control_Project_Archive` | ID `1LHqxeBrKLaRtAeYtz8wBDe7uWzP-uUty`; https://drive.google.com/drive/folders/1LHqxeBrKLaRtAeYtz8wBDe7uWzP-uUty | [LIVE VERIFIED] ساخته و parent آن Root تأیید شد؛ ۹ زیرپوشه از API فهرست شدند. |

### ۹ زیرپوشهٔ تأییدشده از Drive API

| پوشه | ID | لینک |
|---|---|---|
| `00_Project_Governance` | `1G0F4VafuOzaBzHSagmQQSvUMM0U9gFFH` | https://drive.google.com/drive/folders/1G0F4VafuOzaBzHSagmQQSvUMM0U9gFFH |
| `01_Project_Ledger` | `1Qe1EL49_JyOfUNiiixYY7ekVKuv8PESc` | https://drive.google.com/drive/folders/1Qe1EL49_JyOfUNiiixYY7ekVKuv8PESc |
| `02_Project_History` | `1rgtuo68vTAb0CWMnNOQWSv482_yElRr7` | https://drive.google.com/drive/folders/1rgtuo68vTAb0CWMnNOQWSv482_yElRr7 |
| `03_Product_Roadmap` | `1sz543lLb5LxttdipoXr16DXutj0I3Fkv` | https://drive.google.com/drive/folders/1sz543lLb5LxttdipoXr16DXutj0I3Fkv |
| `04_Evidence` | `1rzY5c2XYV1WOkc5xT-TcA2TnrYbuuLh_` | https://drive.google.com/drive/folders/1rzY5c2XYV1WOkc5xT-TcA2TnrYbuuLh_ |
| `05_GitHub_CI_GUI` | `1C-kp6AzVbyuf6gFEFYeacIXyXBJ5IAZt` | https://drive.google.com/drive/folders/1C-kp6AzVbyuf6gFEFYeacIXyXBJ5IAZt |
| `06_Decisions_Permissions` | `13QTYrSmoA8aWZubLpVbZg0VwiphQ9rGY` | https://drive.google.com/drive/folders/13QTYrSmoA8aWZubLpVbZg0VwiphQ9rGY |
| `07_Issues_Risks` | `1r_mvc3FH3uI185OjJsxDudw7OmolIRQJ` | https://drive.google.com/drive/folders/1r_mvc3FH3uI185OjJsxDudw7OmolIRQJ |
| `08_Release_Documentation` | `1K0b9yufjbizmdPC_gMh5QosbxqRWK27L` | https://drive.google.com/drive/folders/1K0b9yufjbizmdPC_gMh5QosbxqRWK27L |

### فایل‌های Drive و verification

Snapshot تاریخی نسخه‌های اولیهٔ Drive (پیش از نسخه‌های تکمیلی): `PROJECT_LEDGER.md` (ID `1ARgT-yeHb5eiw5FB-sG0t3a1KaOioLe8`), `PROJECT_HISTORY.md` (`1BKXgg7ak8Di25IcT4H2b9xU_fYFactRa`), `PRODUCT_ROADMAP.md` (`1XepYMnHbVvIt8QCI1yhhaUZ5lH-PmX8W`), `EVIDENCE_AND_LIMITATIONS.md` (`1jOs41kxLSIAKacxn1_ojALEG0AHt8epD`), `DECISIONS_AND_PERMISSIONS.md` (`1aNhdZ0d7XXI7ei1xgiW3ULAm7KsRoFNV`) و `KNOWN_ISSUES_AND_RISKS.md` (`1I1uijMKPXaDgx6Lmz_RAPsVzei6Kdqzo`). لینک مستقیم هر سند از طریق ID در `drive-api-verification.ndjson` محلی و فایل manifest زیر قابل دسترسی است.

- راهنمای آرشیو: `ARCHIVE_README_FA.md`, ID `1XwzHXpPNV3KPxiedjHSopZiNq4-gbaWm`, https://docs.google.com/document/d/1XwzHXpPNV3KPxiedjHSopZiNq4-gbaWm/edit?usp=drivesdk&ouid=114163414110616951660&rtpof=true&sd=true.
- گزارش Milestone 2 تاریخی: ID `18WaC0ynwQK3lAPAEV6uolSanjthB_rI-`, https://drive.google.com/file/d/18WaC0ynwQK3lAPAEV6uolSanjthB_rI-/view?usp=drivesdk.
- [LIVE VERIFIED] Manifest جامع ۴۹ فایل اول (نام، ID، پوشهٔ parent، webViewLink، size، MD5، SHA-256 محلی): ID `1b81hEzJaWnjkHUaKgoqH-Xf9wY_CRdF7`, https://drive.google.com/file/d/1b81hEzJaWnjkHUaKgoqH-Xf9wY_CRdF7/view?usp=drivesdk. خود manifest نیز با Drive GET تأیید شد؛ اندازه 31,386 bytes، MD5 `491dce4d9de3bc1282bd53943107122c`, SHA-256 محلی `ce368a7058f48478d61775775871227d4cd20020b79b8cbfcad323eb1fe43f9f`.
- [LIVE VERIFIED] در لحظهٔ ثبت snapshot نخست، شمار فایل‌ها پس از بارگذاری manifest برابر ۵۰ بود؛ توزیع پوشه‌ای `00=1, 01=1, 02=20, 03=3, 04=3, 05=19, 06=1, 07=1, 08=1`. آن بسته شامل ۶ سند اصلی (به‌جز SOURCE_INDEX)، README آرشیو، ۳۳ گزارش تاریخی و ۹ فایل evidence بود. این شمارش فقط snapshot تاریخی است؛ Source Index و نسخه‌های تکمیلی بعداً افزوده شدند و در بخش‌های ۸ و ۱۰ ثبت شده‌اند.
- [LIVE VERIFIED] فایل‌های قبلی حفظ شدند؛ هیچ فایل Drive حذف یا overwrite نشده است. API verification و checksum manifest در مسیر محلی `/tmp/titan-doc-archive/drive-api-verification.ndjson` و `/tmp/titan-doc-archive/output/DRIVE_ARCHIVE_MANIFEST_20261226.json` نیز موجودند.

## ۵) Task Card و تاریخچهٔ مالک

- [OWNER CONFIRMED] Task Card کامل: `/home/ubuntu/upload/pasted_content.txt`؛ ۶۵۶ خط طبق index قبلی؛ محدودهٔ هفت سند، evidence tags, structure Drive, `INC-001` و قواعد GitHub.
- [HISTORICAL EVIDENCE] Task files index محلی: `/home/ubuntu/.mcp/tool-results/2026-12-26_15-35-44.835289684_manus-tasks_list_task_files_508647dd.txt`; ۱۰۰ مورد اول و offset=100 بررسی شدند.
- [HISTORICAL EVIDENCE] گزارش‌های Phase01/02/03 در Task artifacts index موجودند؛ فهرست آن‌ها در گزارش تاریخی این Task است. آن‌ها گزارش تاریخی‌اند و جای manifest/log زنده را نمی‌گیرند.
- [OWNER CONFIRMED] فایل‌های canonical قدیمی که کاربر گفت قبلاً ساخته شده‌اند، در جست‌وجوی read-only قبلی پیدا نشدند؛ سندهای حاضر «بازیابی نسخهٔ قدیمی» معرفی نمی‌شوند.

## ۶) منابع فنی بیرونی برای اجرای آینده

هیچ web search مستقلی برای انتخاب API/library انجام نشده، چون scope این مأموریت مستندسازی براساس سورس موجود و evidenceهای حاضر است. پیشنهادهای roadmap دربارهٔ APIهای احتمالی باید قبل از implementation با مستندات رسمی همان زمان verify شوند. در وضعیت فعلی، کد فقط WMI/Windows APIs/NVML مشاهده‌شده را به‌عنوان implementation موجود ثابت می‌کند.

## ۷) فایل‌های این بسته

- [`PROJECT_LEDGER.md`](PROJECT_LEDGER.md)
- [`PROJECT_HISTORY.md`](PROJECT_HISTORY.md)
- [`EVIDENCE_AND_LIMITATIONS.md`](EVIDENCE_AND_LIMITATIONS.md)
- [`PRODUCT_ROADMAP.md`](PRODUCT_ROADMAP.md)
- [`DECISIONS_AND_PERMISSIONS.md`](DECISIONS_AND_PERMISSIONS.md)
- [`KNOWN_ISSUES_AND_RISKS.md`](KNOWN_ISSUES_AND_RISKS.md)
- [`SOURCE_INDEX.md`](SOURCE_INDEX.md)

## ۸) به‌روزرسانی انتشار جاری — ۲۰۲۶-۱۲-۲۶

### GitHub docs-only

| منبع | نوع | وضعیت واقعی |
|---|---|---|
| https://github.com/Mousapour-Lab/titan-control/tree/docs/titan-master-documentation-20261226/docs/project-governance | [LIVE VERIFIED] branch/document path | branch مستقل مستندات؛ base از `main` با SHA `0011fc76670c8da8fa417dab4bfa1120adf2e8da`. |
| https://github.com/Mousapour-Lab/titan-control/commit/2902c60b3a6a4c6b6b7df2b41bd335f181495fbd | [LIVE VERIFIED] commit | فقط هفت Markdown مجاز؛ پیام شامل `[skip ci]`. |
| https://github.com/Mousapour-Lab/titan-control/pull/4 | [LIVE VERIFIED] PR #4 | باز و ادغام‌نشده؛ head در زمان مشاهده `2902c60b3a6a4c6b6b7df2b41bd335f181495fbd`; PR #3 تغییر نکرده است. |
| https://docs.github.com/actions/managing-workflow-runs/skipping-workflow-runs | [LIVE VERIFIED] مستند رسمی GitHub | دستور `[skip ci]` در commit message، workflowهای `push` و `pull_request` را skip می‌کند. پس از انتشار، Actions API برای SHA `2902c60...` هیچ runی نشان نداد؛ workflow اجرا نشد. |

### Drive — اسناد نسخه‌دار و آرشیو

- آرشیو: [TITAN_Control_Project_Archive](https://drive.google.com/drive/folders/1LHqxeBrKLaRtAeYtz8wBDe7uWzP-uUty) — ID `1LHqxeBrKLaRtAeYtz8wBDe7uWzP-uUty`; زیرپوشهٔ والد مستقلاً از Drive API تأیید شده است.
- پوشه‌های اسناد: [00_Project_Governance](https://drive.google.com/drive/folders/1G0F4VafuOzaBzHSagmQQSvUMM0U9gFFH), [01_Project_Ledger](https://drive.google.com/drive/folders/1Qe1EL49_JyOfUNiiixYY7ekVKuv8PESc), [02_Project_History](https://drive.google.com/drive/folders/1rgtuo68vTAb0CWMnNOQWSv482_yElRr7), [03_Product_Roadmap](https://drive.google.com/drive/folders/1sz543lLb5LxttdipoXr16DXutj0I3Fkv), [04_Evidence](https://drive.google.com/drive/folders/1rzY5c2XYV1WOkc5xT-TcA2TnrYbuuLh_), [06_Decisions_Permissions](https://drive.google.com/drive/folders/13QTYrSmoA8aWZubLpVbZg0VwiphQ9rGY), [07_Issues_Risks](https://drive.google.com/drive/folders/1r_mvc3FH3uI185OjJsxDudw7OmolIRQJ).
- هفت فایل نسخه‌دار اولیه (`*_20261226_v1.md`) از API تأیید شدند؛ جزئیات metadata در `/tmp/titan-doc-archive/drive-final-docs-v1.json` و verification dump ثبت شده است. نسخه‌های v1 حفظ شدند.
- [LIVE VERIFIED] این نسخه‌ها snapshot commit اول مستندات‌اند. شش نسخهٔ تکمیلی v2، Source Index نسخهٔ v3، شش نسخهٔ نهایی v3 و Source Index نسخهٔ v4 با نام‌های جدید افزوده شده‌اند؛ manifest checksum نهایی نیز جداگانه در `04_Evidence` ثبت می‌شود. فایل‌های قبلی حذف یا overwrite نشده‌اند.
- Manifest نخست آرشیو ۵۰ فایل اولیه: https://drive.google.com/file/d/1b81hEzJaWnjkHUaKgoqH-Xf9wY_CRdF7/view?usp=drivesdk. این manifest محتوای uploadهای بعدی را شامل نمی‌شود؛ برای نسخه‌های نهایی به manifest افزودهٔ جداگانه در پوشهٔ Evidence رجوع شود.

## ۹) تحویل نهایی این بسته

- فایل‌های محلی: `/tmp/titan-doc-archive/output/docs/project-governance/`.
- فایل‌های GitHub: هفت سند زیر `docs/project-governance/` در branch مستقل و PR #4 فوق؛ هیچ merge، source-code change یا workflow change انجام نشد و هیچ CI/Workflow/Product test اجرا نشده است.
- آرشیو Drive: پوشه و نسخه‌های نام‌دار v1، v2 و نسخه‌های نهایی v3/v4؛ نسخه‌های قدیمی حذف یا overwrite نشده‌اند. Manifest checksum نهایی نیز به‌صورت فایل جداگانه در `04_Evidence` قرار می‌گیرد.
- `INC-001 — OPEN / UNRESOLVED` باز می‌ماند؛ هیچ انتساب قطعی به `1cb3ffff...` داده نشده است.

## ۱۰) تکمیل نهایی انتشار و نسخه‌های Drive — ۲۰۲۶-۱۲-۲۶

### GitHub

- [LIVE VERIFIED] PR مستنداتی: https://github.com/Mousapour-Lab/titan-control/pull/4 — branch `docs/titan-master-documentation-20261226`، base `main` با SHA `0011fc76670c8da8fa417dab4bfa1120adf2e8da`. PR هنگام بررسی باز و ادغام‌نشده بود؛ PR API دقیقاً هفت Markdown زیر `docs/project-governance/` را نشان داد.
- [LIVE VERIFIED] commit تکمیلی `1afe28724da034ce877f364bd04f625c1a0325d2`: https://github.com/Mousapour-Lab/titan-control/commit/1afe28724da034ce877f364bd04f625c1a0325d2 — پیام دارای `[skip ci]`. Actions API برای این SHA صفر workflow run برگرداند. این commit پنج سند را با وضعیت PR و آرشیو تکمیل کرد.
- [LIVE VERIFIED] دو commit بعدی فقط Source Index را تغییر دادند: `e7893865d6e686a6975fc685296fb81bf819240a` ثبت لینک‌های v2 Drive را تکمیل کرد و `08c0899719dc7953b89d76984b87e811c0b69b0b` عبارت‌های زمان‌دار را اصلاح کرد. هر دو پیام دارای `[skip ci]` بودند و Actions API برای هر SHA صفر workflow run برگرداند. لینک‌های commit: https://github.com/Mousapour-Lab/titan-control/commit/e7893865d6e686a6975fc685296fb81bf819240a و https://github.com/Mousapour-Lab/titan-control/commit/08c0899719dc7953b89d76984b87e811c0b69b0b.
- [LIVE VERIFIED] Source Index نهایی پس از انتشار در همین branch/PR نگهداری می‌شود. لینک PR بالا مرجع زندهٔ SHA نهایی است. هیچ merge انجام نشده و PR #3 دست‌نخورده مانده است.

### فایل‌های نسخه‌دار تأییدشده در Drive

پوشهٔ آرشیو: https://drive.google.com/drive/folders/1LHqxeBrKLaRtAeYtz8wBDe7uWzP-uUty . شش فایل زیر با Drive API از نظر ID، نام، MIME `text/markdown`، parent، لینک، اندازه و MD5 تأیید شده‌اند. SHA-256 در manifest تکمیلی ثبت می‌شود.

| سند | فایل Drive | لینک مستقیم |
|---|---|---|
| `PROJECT_LEDGER` | `PROJECT_LEDGER_20261226_v2.md` | https://docs.google.com/document/d/1xAsseMu6JoXkZWY6oSercFX6nZvky-kY/edit?usp=drivesdk&ouid=114163414110616951660&rtpof=true&sd=true |
| `PROJECT_HISTORY` | `PROJECT_HISTORY_20261226_v2.md` | https://docs.google.com/document/d/12_yqglZVFMfh-RyxavNSt__NG911tjtI/edit?usp=drivesdk&ouid=114163414110616951660&rtpof=true&sd=true |
| `PRODUCT_ROADMAP` | `PRODUCT_ROADMAP_20261226_v2.md` | https://docs.google.com/document/d/1Dx1u6q59iFdTwViRg_aZqQVARfanvjEN/edit?usp=drivesdk&ouid=114163414110616951660&rtpof=true&sd=true |
| `EVIDENCE_AND_LIMITATIONS` | `EVIDENCE_AND_LIMITATIONS_20261226_v2.md` | https://docs.google.com/document/d/1K76dSlH8BC_y7SVazfWVLcYZj_rOTXZn/edit?usp=drivesdk&ouid=114163414110616951660&rtpof=true&sd=true |
| `DECISIONS_AND_PERMISSIONS` | `DECISIONS_AND_PERMISSIONS_20261226_v2.md` | https://docs.google.com/document/d/1CBq9GFMty3bC9NfUUPF5qHz2uNA3nX1A/edit?usp=drivesdk&ouid=114163414110616951660&rtpof=true&sd=true |
| `KNOWN_ISSUES_AND_RISKS` | `KNOWN_ISSUES_AND_RISKS_20261226_v2.md` | https://docs.google.com/document/d/18fb-qDsnC1Df7z4oXn1n_9L4L8sWQ6gF/edit?usp=drivesdk&ouid=114163414110616951660&rtpof=true&sd=true |


نسخهٔ `SOURCE_INDEX_20261226_v3.md` یک snapshot میانی در پوشهٔ `00_Project_Governance` است؛ ID `1TkFZMwo0hQf6p7YLhLrNjoC9JRb79WQF` و metadata آن با Drive API تأیید شد. نسخهٔ جاری v4 و manifest تکمیلی در بخش ۱۱ ثبت می‌شوند؛ نسخه‌های قبلی حفظ شده‌اند.

## ۱۱) وضعیت نهایی پس از اصلاحات و کنترل انتشار — ۲۰۲۶-۱۲-۲۶

### GitHub و PR #4

- [LIVE VERIFIED] commit به‌روزرسانی شش سند: `470b7a27d8e86b5574ff7d6d39949754836f9f50` — https://github.com/Mousapour-Lab/titan-control/commit/470b7a27d8e86b5574ff7d6d39949754836f9f50 . پیام commit شامل `[skip ci]` است؛ Actions API برای این SHA صفر run گزارش کرد.
- [LIVE VERIFIED] PR #4: https://github.com/Mousapour-Lab/titan-control/pull/4 — باز و ادغام‌نشده؛ branch `docs/titan-master-documentation-20261226`، base `main`، هفت مسیر مجاز. `main` در SHA `0011fc76670c8da8fa417dab4bfa1120adf2e8da` ماند؛ PR #3 دست‌نخورده است.
- [LIVE VERIFIED] commit قبلی branch `51ac7d23713460d8a70ca93ca4ab7f3df955eb6f` نیز `[skip ci]` داشت و برایش صفر workflow run ثبت شده بود. سایر commitها در بخش ۱۰ آمده‌اند.

### شش سند نهایی v3 در Drive

همهٔ موارد با `gws drive files get` بررسی شدند: ID/name/parent/webViewLink/MIME/size/MD5 با metadata API منطبق‌اند؛ local MD5 و size نیز یکسان است. SHA-256 محلی این snapshot در `/tmp/titan-doc-archive/drive-final-docs-v3.json` آمده است.

| سند | ID | لینک Drive | Size | MD5 |
|---|---|---|---:|---|
| `PROJECT_LEDGER_20261226_v3.md` | `1JEiTISHfM3nijQSpRqvJUPpDlencABBZ` | https://docs.google.com/document/d/1JEiTISHfM3nijQSpRqvJUPpDlencABBZ/edit?usp=drivesdk&ouid=114163414110616951660&rtpof=true&sd=true | 39127 | `3a7a44bb00185abaf6922fde6c44074b` |
| `PROJECT_HISTORY_20261226_v3.md` | `1LrmQ2z3zM8lBUamkNGm1vKxocAa6R6bW` | https://docs.google.com/document/d/1LrmQ2z3zM8lBUamkNGm1vKxocAa6R6bW/edit?usp=drivesdk&ouid=114163414110616951660&rtpof=true&sd=true | 20703 | `04a64f10179820a6b38a85b00bc95af4` |
| `EVIDENCE_AND_LIMITATIONS_20261226_v3.md` | `1DBJctpgR-507gXff_tMPJJpVRF9cnlgW` | https://docs.google.com/document/d/1DBJctpgR-507gXff_tMPJJpVRF9cnlgW/edit?usp=drivesdk&ouid=114163414110616951660&rtpof=true&sd=true | 34243 | `82e1f4b68b6945c49e424a98a498620b` |
| `PRODUCT_ROADMAP_20261226_v3.md` | `1x7DASNF7U2_b73lHkPKe6zZABlNWCcvb` | https://docs.google.com/document/d/1x7DASNF7U2_b73lHkPKe6zZABlNWCcvb/edit?usp=drivesdk&ouid=114163414110616951660&rtpof=true&sd=true | 23121 | `dd97aae4f901781ab29e5ee87f97cf3d` |
| `DECISIONS_AND_PERMISSIONS_20261226_v3.md` | `1AYDWnF3FR1HxGqFM-dnK9Ll-bfeyUc4T` | https://docs.google.com/document/d/1AYDWnF3FR1HxGqFM-dnK9Ll-bfeyUc4T/edit?usp=drivesdk&ouid=114163414110616951660&rtpof=true&sd=true | 16611 | `fc7da26bad2d75358f7636c3a518f2b7` |
| `KNOWN_ISSUES_AND_RISKS_20261226_v3.md` | `15zYYgPKr56mJslzbSyMIwj1dlWZgRAwj` | https://docs.google.com/document/d/15zYYgPKr56mJslzbSyMIwj1dlWZgRAwj/edit?usp=drivesdk&ouid=114163414110616951660&rtpof=true&sd=true | 10994 | `a7e7672ead49a327796e2b96e167c043` |

- [LIVE VERIFIED] Source Index snapshot فعلی نیز با نام نسخه‌دار مستقل در `00_Project_Governance` نگهداری می‌شود؛ نسخه‌های قبلی v1 تا v3 حفظ می‌شوند. Manifest checksum نهایی که هفت سند را پوشش می‌دهد، فایل جداگانه‌ای در `04_Evidence` است.
- [LIVE VERIFIED] مسیر محلی metadata تأییدشده: `/tmp/titan-doc-archive/drive-final-docs-v3.json`; هیچ Drive item حذف یا overwrite نشد.
