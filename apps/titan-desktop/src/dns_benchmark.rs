//! Owner-supplied DNS benchmark core (classic DNS over UDP/53 with TCP
//! fallback), integrated 2026-12-27 for the Network Center.
//!
//! The provider catalog below is a *seed* list: every endpoint still needs
//! review against its official source before it may be shown as verified,
//! and every privacy status is `Unknown`. The benchmark is read-only — it
//! never changes Windows DNS settings. The only adaptation from the
//! supplied source is `compare_report_quality` being `pub(crate)` so the
//! UI layer sorts with exactly the same ranking logic.
use rand::random;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::HashSet,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpStream, UdpSocket},
    sync::{Semaphore, mpsc},
    task::JoinSet,
    time::timeout,
};

/// هر تغییری در Catalog باید این مقدار را عوض کند تا Cache قدیمی Full Scan شود.
pub const DNS_CATALOG_REVISION: &str = "dns-seed-v1";

/// تنها نام‌های ثابت و عمومیِ آزمایشی استفاده می‌شوند؛
/// تاریخچهٔ مرور کاربر هیچ‌وقت برای Benchmark استفاده نمی‌شود.
pub const GLOBAL_TEST_HOSTNAMES: &[&str] = &[
    "example.com",
    "example.net",
    "cloudflare.com",
    "microsoft.com",
    "wikipedia.org",
];

pub const DNS_PRIVACY_NOTICE: &str = "Benchmark فقط hostnameهای ثابت آزمایشی را به Resolverهای انتخاب‌شده Query می‌کند. \
     DNS کلاسیک UDP/TCP رمزنگاری یا احراز هویت نمی‌شود و شبکه ممکن است آن را Intercept کند. \
     این آزمایش Ping سرور بازی را اندازه نمی‌گیرد و DNS ویندوز را تغییر نمی‌دهد.";

pub const R6_EU_PROFILE_NOTE: &str = "این پروفایل فقط DNS Lookup نام‌هایی را اندازه می‌گیرد که از منبع رسمی Ubisoft تأیید شده‌اند. \
     این نتیجه Ping سرور Match، انتخاب منطقهٔ بازی یا تضمین کاهش Ping نیست.";

pub const PROVIDERS_NEEDING_ENDPOINT_REVIEW: &[&str] = &[
    "403.online",
    "Radar Game",
    "DNS4EU",
    "NextDNS (user/profile-specific configuration may be required)",
    "Control D (profile-specific configuration may be required)",
    "Mullvad DNS (verify current service status before adding)",
    "DNS0.eu (verify current service status before adding)",
    "ISP DNS addresses (must be obtained for the actual network; do not guess)",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterClass {
    Standard,
    Security,
    Family,
    AdsAndTrackers,
    Configurable,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolverScope {
    /// Seed list of commonly used public resolvers.
    GlobalPublicSeed,
    /// Extra regional/public candidates; disabled unless the user enables them.
    AdditionalPublicCandidate,
    /// Private, loopback, or otherwise local resolver. Requires explicit opt-in.
    NetworkLocalCandidate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceStatus {
    /// Seed data only; official source has not been directly reviewed in this delivery.
    SeedNeedsOfficialReview,
    /// User supplied this endpoint.
    UserProvided,
    /// Set only after direct review of the official source.
    OfficiallyReviewed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyStatus {
    Unknown,
}

#[derive(Clone, Copy, Debug)]
pub struct ServerSeed {
    pub id: &'static str,
    pub ip: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct ResolverProfile {
    pub id: &'static str,
    pub provider: &'static str,
    pub variant: &'static str,
    pub region_label: &'static str,
    pub scope: ResolverScope,
    pub filter_class: FilterClass,
    pub privacy_status: PrivacyStatus,
    pub evidence_status: EvidenceStatus,

    /// مرجع برای بررسی Agent است؛ وجود URL در اینجا به معنی بررسی یا تأیید آن نیست.
    pub source_reference_for_review: Option<&'static str>,

    /// فقط Seedهای عمومی اصلی در Full Scan پیش‌فرض وارد می‌شوند.
    pub default_full_scan: bool,

    pub note: &'static str,
    pub servers: &'static [ServerSeed],
}

macro_rules! profile {
    (
        $id:literal,
        $provider:literal,
        $variant:literal,
        $region:literal,
        $scope:expr,
        $filter:expr,
        $default_full_scan:expr,
        $source:expr,
        $note:literal,
        $servers:expr
    ) => {
        ResolverProfile {
            id: $id,
            provider: $provider,
            variant: $variant,
            region_label: $region,
            scope: $scope,
            filter_class: $filter,
            privacy_status: PrivacyStatus::Unknown,
            evidence_status: EvidenceStatus::SeedNeedsOfficialReview,
            source_reference_for_review: $source,
            default_full_scan: $default_full_scan,
            note: $note,
            servers: $servers,
        }
    };
}

/// این فهرست عمداً «Catalog کامل جهان» نامیده نشده است.
///
/// همهٔ موارد این جدول هنوز نیازمند بازبینی رسمی‌اند.
/// برای جلوگیری از اشتباه:
/// - Seedهای اصلی جهانی به‌صورت پیش‌فرض قابل Benchmark هستند، اما باید در UI با هشدار نمایش داده شوند.
/// - Candidateهای منطقه‌ای و ایرانی فقط با انتخاب صریح کاربر اسکن می‌شوند.
/// - هیچ‌کدام از موارد زیر را Verified یا Privacy-reviewed نمایش ندهید.
pub static DNS_CATALOG: &[ResolverProfile] = &[
    profile!(
        "cloudflare-standard",
        "Cloudflare",
        "Standard",
        "Global",
        ResolverScope::GlobalPublicSeed,
        FilterClass::Standard,
        true,
        Some("https://developers.cloudflare.com/1.1.1.1/ip-addresses/"),
        "Seed endpoint; review current official documentation before marking verified.",
        &[
            ServerSeed {
                id: "v4-primary",
                ip: "1.1.1.1"
            },
            ServerSeed {
                id: "v4-secondary",
                ip: "1.0.0.1"
            },
            ServerSeed {
                id: "v6-primary",
                ip: "2606:4700:4700::1111"
            },
            ServerSeed {
                id: "v6-secondary",
                ip: "2606:4700:4700::1001"
            },
        ]
    ),
    profile!(
        "cloudflare-security",
        "Cloudflare",
        "Security",
        "Global",
        ResolverScope::GlobalPublicSeed,
        FilterClass::Security,
        true,
        Some("https://developers.cloudflare.com/1.1.1.1/ip-addresses/"),
        "Security-profile seed; filtering behavior requires current official-source review.",
        &[
            ServerSeed {
                id: "v4-primary",
                ip: "1.1.1.2"
            },
            ServerSeed {
                id: "v4-secondary",
                ip: "1.0.0.2"
            },
            ServerSeed {
                id: "v6-primary",
                ip: "2606:4700:4700::1112"
            },
            ServerSeed {
                id: "v6-secondary",
                ip: "2606:4700:4700::1002"
            },
        ]
    ),
    profile!(
        "cloudflare-family",
        "Cloudflare",
        "Family",
        "Global",
        ResolverScope::GlobalPublicSeed,
        FilterClass::Family,
        true,
        Some("https://developers.cloudflare.com/1.1.1.1/ip-addresses/"),
        "Family-profile seed; filtering behavior requires current official-source review.",
        &[
            ServerSeed {
                id: "v4-primary",
                ip: "1.1.1.3"
            },
            ServerSeed {
                id: "v4-secondary",
                ip: "1.0.0.3"
            },
            ServerSeed {
                id: "v6-primary",
                ip: "2606:4700:4700::1113"
            },
            ServerSeed {
                id: "v6-secondary",
                ip: "2606:4700:4700::1003"
            },
        ]
    ),
    profile!(
        "google-public",
        "Google Public DNS",
        "Standard",
        "Global",
        ResolverScope::GlobalPublicSeed,
        FilterClass::Standard,
        true,
        Some("https://developers.google.com/speed/public-dns/docs/using"),
        "Seed endpoint; review current official documentation before marking verified.",
        &[
            ServerSeed {
                id: "v4-primary",
                ip: "8.8.8.8"
            },
            ServerSeed {
                id: "v4-secondary",
                ip: "8.8.4.4"
            },
            ServerSeed {
                id: "v6-primary",
                ip: "2001:4860:4860::8888"
            },
            ServerSeed {
                id: "v6-secondary",
                ip: "2001:4860:4860::8844"
            },
        ]
    ),
    profile!(
        "quad9-secure",
        "Quad9",
        "Secure",
        "Global",
        ResolverScope::GlobalPublicSeed,
        FilterClass::Security,
        true,
        Some("https://quad9.net/service/service-addresses-and-features/"),
        "Seed endpoint; review current official documentation before marking verified.",
        &[
            ServerSeed {
                id: "v4-primary",
                ip: "9.9.9.9"
            },
            ServerSeed {
                id: "v4-secondary",
                ip: "149.112.112.112"
            },
            ServerSeed {
                id: "v6-primary",
                ip: "2620:fe::fe"
            },
            ServerSeed {
                id: "v6-secondary",
                ip: "2620:fe::9"
            },
        ]
    ),
    profile!(
        "opendns-standard",
        "Cisco OpenDNS",
        "Standard",
        "Global",
        ResolverScope::GlobalPublicSeed,
        FilterClass::Configurable,
        true,
        Some("https://support.opendns.com/hc/en-us/articles/227986767-OpenDNS-IPv4-Addresses"),
        "Seed endpoint; account/configuration may affect behavior; review official docs.",
        &[
            ServerSeed {
                id: "v4-primary",
                ip: "208.67.222.222"
            },
            ServerSeed {
                id: "v4-secondary",
                ip: "208.67.220.220"
            },
        ]
    ),
    profile!(
        "opendns-familyshield",
        "Cisco OpenDNS",
        "FamilyShield",
        "Global",
        ResolverScope::GlobalPublicSeed,
        FilterClass::Family,
        true,
        Some("https://support.opendns.com/hc/en-us/articles/227986767-OpenDNS-IPv4-Addresses"),
        "FamilyShield seed; review current official documentation before marking verified.",
        &[
            ServerSeed {
                id: "v4-primary",
                ip: "208.67.222.123"
            },
            ServerSeed {
                id: "v4-secondary",
                ip: "208.67.220.123"
            },
        ]
    ),
    profile!(
        "adguard-default",
        "AdGuard DNS",
        "Default",
        "Global",
        ResolverScope::GlobalPublicSeed,
        FilterClass::AdsAndTrackers,
        true,
        Some("https://adguard-dns.io/kb/general/dns-providers/"),
        "Seed endpoint; filtering and transport claims require current official-source review.",
        &[
            ServerSeed {
                id: "v4-primary",
                ip: "94.140.14.14"
            },
            ServerSeed {
                id: "v4-secondary",
                ip: "94.140.15.15"
            },
            ServerSeed {
                id: "v6-primary",
                ip: "2a10:50c0::ad1:ff"
            },
            ServerSeed {
                id: "v6-secondary",
                ip: "2a10:50c0::ad2:ff"
            },
        ]
    ),
    profile!(
        "adguard-family",
        "AdGuard DNS",
        "Family",
        "Global",
        ResolverScope::GlobalPublicSeed,
        FilterClass::Family,
        true,
        Some("https://adguard-dns.io/kb/general/dns-providers/"),
        "Family-profile seed; filtering behavior requires current official-source review.",
        &[
            ServerSeed {
                id: "v4-primary",
                ip: "94.140.14.15"
            },
            ServerSeed {
                id: "v4-secondary",
                ip: "94.140.15.16"
            },
            ServerSeed {
                id: "v6-primary",
                ip: "2a10:50c0::bad1:ff"
            },
            ServerSeed {
                id: "v6-secondary",
                ip: "2a10:50c0::bad2:ff"
            },
        ]
    ),
    profile!(
        "cleanbrowsing-security",
        "CleanBrowsing",
        "Security",
        "Global",
        ResolverScope::GlobalPublicSeed,
        FilterClass::Security,
        true,
        Some("https://cleanbrowsing.org/filters/"),
        "Seed endpoint; review current official documentation before marking verified.",
        &[
            ServerSeed {
                id: "v4-primary",
                ip: "185.228.168.9"
            },
            ServerSeed {
                id: "v4-secondary",
                ip: "185.228.169.9"
            },
        ]
    ),
    profile!(
        "cleanbrowsing-family",
        "CleanBrowsing",
        "Family",
        "Global",
        ResolverScope::GlobalPublicSeed,
        FilterClass::Family,
        true,
        Some("https://cleanbrowsing.org/filters/"),
        "Seed endpoint; review current official documentation before marking verified.",
        &[
            ServerSeed {
                id: "v4-primary",
                ip: "185.228.168.168"
            },
            ServerSeed {
                id: "v4-secondary",
                ip: "185.228.169.168"
            },
        ]
    ),
    // Candidateهای زیر پیش‌فرض اسکن نمی‌شوند.
    // آدرس‌ها باید با منابع رسمی و وضعیت فعلی سرویس دوباره بررسی شوند.
    profile!(
        "yandex-standard-candidate",
        "Yandex DNS",
        "Standard candidate",
        "Regional candidate",
        ResolverScope::AdditionalPublicCandidate,
        FilterClass::Standard,
        false,
        Some("https://dns.yandex.com/"),
        "Unverified regional seed; opt-in and official-source review required.",
        &[
            ServerSeed {
                id: "primary",
                ip: "77.88.8.8"
            },
            ServerSeed {
                id: "secondary",
                ip: "77.88.8.1"
            },
        ]
    ),
    profile!(
        "yandex-safe-candidate",
        "Yandex DNS",
        "Safe candidate",
        "Regional candidate",
        ResolverScope::AdditionalPublicCandidate,
        FilterClass::Security,
        false,
        Some("https://dns.yandex.com/"),
        "Unverified regional seed; opt-in and official-source review required.",
        &[
            ServerSeed {
                id: "primary",
                ip: "77.88.8.2"
            },
            ServerSeed {
                id: "secondary",
                ip: "77.88.8.1"
            },
        ]
    ),
    profile!(
        "yandex-family-candidate",
        "Yandex DNS",
        "Family candidate",
        "Regional candidate",
        ResolverScope::AdditionalPublicCandidate,
        FilterClass::Family,
        false,
        Some("https://dns.yandex.com/"),
        "Unverified regional seed; opt-in and official-source review required.",
        &[
            ServerSeed {
                id: "primary",
                ip: "77.88.8.3"
            },
            ServerSeed {
                id: "secondary",
                ip: "77.88.8.1"
            },
        ]
    ),
    profile!(
        "cira-shield-candidate",
        "CIRA Canadian Shield",
        "Protected candidate",
        "Canada candidate",
        ResolverScope::AdditionalPublicCandidate,
        FilterClass::Security,
        false,
        Some("https://www.cira.ca/en/canadian-shield/"),
        "Unverified regional seed; verify exact current profile addresses officially.",
        &[
            ServerSeed {
                id: "primary",
                ip: "149.112.121.10"
            },
            ServerSeed {
                id: "secondary",
                ip: "149.112.122.10"
            },
        ]
    ),
    profile!(
        "dns-watch-candidate",
        "DNS.WATCH",
        "Standard candidate",
        "Europe candidate",
        ResolverScope::AdditionalPublicCandidate,
        FilterClass::Standard,
        false,
        Some("https://dns.watch/"),
        "Unverified seed; verify that the public recursive service is still active.",
        &[
            ServerSeed {
                id: "primary",
                ip: "84.200.69.80"
            },
            ServerSeed {
                id: "secondary",
                ip: "84.200.70.40"
            },
        ]
    ),
    profile!(
        "dns-sb-candidate",
        "DNS.SB",
        "Standard candidate",
        "Europe candidate",
        ResolverScope::AdditionalPublicCandidate,
        FilterClass::Standard,
        false,
        None,
        "Third-party-reported seed; official source and current status must be found.",
        &[
            ServerSeed {
                id: "primary",
                ip: "185.222.222.222"
            },
            ServerSeed {
                id: "secondary",
                ip: "45.11.45.11"
            },
        ]
    ),
    profile!(
        "uncensored-dns-candidate",
        "UncensoredDNS",
        "Standard candidate",
        "Europe candidate",
        ResolverScope::AdditionalPublicCandidate,
        FilterClass::Standard,
        false,
        None,
        "Unverified seed; official source and current status must be found.",
        &[
            ServerSeed {
                id: "primary",
                ip: "91.239.100.100"
            },
            ServerSeed {
                id: "secondary",
                ip: "89.233.43.71"
            },
        ]
    ),
    profile!(
        "alidns-candidate",
        "Alibaba AliDNS",
        "Standard candidate",
        "East Asia candidate",
        ResolverScope::AdditionalPublicCandidate,
        FilterClass::Standard,
        false,
        Some("https://alidns.com/"),
        "Unverified regional seed; verify current public-recursive status officially.",
        &[
            ServerSeed {
                id: "primary",
                ip: "223.5.5.5"
            },
            ServerSeed {
                id: "secondary",
                ip: "223.6.6.6"
            },
        ]
    ),
    profile!(
        "dnspod-candidate",
        "Tencent DNSPod",
        "Standard candidate",
        "East Asia candidate",
        ResolverScope::AdditionalPublicCandidate,
        FilterClass::Standard,
        false,
        Some("https://www.dnspod.com/"),
        "Unverified regional seed; verify current public-recursive status officially.",
        &[ServerSeed {
            id: "primary",
            ip: "119.29.29.29"
        }]
    ),
    profile!(
        "114dns-candidate",
        "114DNS",
        "Standard candidate",
        "East Asia candidate",
        ResolverScope::AdditionalPublicCandidate,
        FilterClass::Standard,
        false,
        Some("https://www.114dns.com/"),
        "Unverified regional seed; verify current public-recursive status officially.",
        &[
            ServerSeed {
                id: "primary",
                ip: "114.114.114.114"
            },
            ServerSeed {
                id: "secondary",
                ip: "114.114.115.115"
            },
        ]
    ),
    profile!(
        "baidu-dns-candidate",
        "Baidu Public DNS",
        "Standard candidate",
        "East Asia candidate",
        ResolverScope::AdditionalPublicCandidate,
        FilterClass::Standard,
        false,
        Some("https://dudns.baidu.com/"),
        "Unverified regional seed; verify current public-recursive status officially.",
        &[ServerSeed {
            id: "primary",
            ip: "180.76.76.76"
        }]
    ),
    profile!(
        "quad101-candidate",
        "TWNIC Quad101",
        "Standard candidate",
        "Taiwan candidate",
        ResolverScope::AdditionalPublicCandidate,
        FilterClass::Standard,
        false,
        None,
        "Unverified regional seed; find and review current official endpoint documentation.",
        &[
            ServerSeed {
                id: "primary",
                ip: "101.101.101.101"
            },
            ServerSeed {
                id: "secondary",
                ip: "101.102.103.104"
            },
        ]
    ),
    // Iranian candidates: deliberately opt-in only; none are marked verified.
    profile!(
        "shecan-candidate",
        "Shecan",
        "Reported endpoint candidate",
        "Iran candidate",
        ResolverScope::AdditionalPublicCandidate,
        FilterClass::Unknown,
        false,
        None,
        "Reported candidate only; confirm endpoint and service scope from an official source.",
        &[
            ServerSeed {
                id: "reported-1",
                ip: "178.22.122.100"
            },
            ServerSeed {
                id: "reported-2",
                ip: "185.51.200.2"
            },
        ]
    ),
    profile!(
        "electro-candidate",
        "Electro",
        "Reported endpoint candidate",
        "Iran candidate",
        ResolverScope::AdditionalPublicCandidate,
        FilterClass::Unknown,
        false,
        None,
        "Reported candidate only; confirm endpoint and service scope from an official source.",
        &[
            ServerSeed {
                id: "reported-1",
                ip: "78.157.42.100"
            },
            ServerSeed {
                id: "reported-2",
                ip: "78.157.42.101"
            },
        ]
    ),
    profile!(
        "begzar-candidate",
        "Begzar",
        "Reported endpoint candidate",
        "Iran candidate",
        ResolverScope::AdditionalPublicCandidate,
        FilterClass::Unknown,
        false,
        None,
        "Reported candidate only; confirm endpoint and service scope from an official source.",
        &[
            ServerSeed {
                id: "reported-1",
                ip: "185.55.226.26"
            },
            ServerSeed {
                id: "reported-2",
                ip: "185.55.225.25"
            },
        ]
    ),
];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResolverEndpoint {
    pub endpoint_id: String,
    pub profile_id: String,
    pub provider: String,
    pub variant: String,
    pub region_label: String,
    pub address: String,
    pub port: u16,
    pub scope: ResolverScope,
    pub filter_class: FilterClass,
    pub privacy_status: PrivacyStatus,
    pub evidence_status: EvidenceStatus,
    pub source_reference_for_review: Option<String>,
    pub note: String,
}

impl ResolverEndpoint {
    pub fn socket_addr(&self) -> Result<SocketAddr, String> {
        let ip = self
            .address
            .parse::<IpAddr>()
            .map_err(|e| format!("Invalid resolver IP {}: {e}", self.address))?;

        Ok(SocketAddr::new(ip, self.port))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CatalogSelection {
    pub include_global_seed_list: bool,
    pub include_additional_candidates: bool,
    pub include_network_local_candidates: bool,
}

impl Default for CatalogSelection {
    fn default() -> Self {
        Self {
            include_global_seed_list: true,
            include_additional_candidates: false,
            include_network_local_candidates: false,
        }
    }
}

pub fn select_catalog_endpoints(
    selection: CatalogSelection,
) -> Result<Vec<ResolverEndpoint>, String> {
    let mut result = Vec::new();

    for profile in DNS_CATALOG {
        let include_profile = match profile.scope {
            ResolverScope::GlobalPublicSeed => {
                selection.include_global_seed_list && profile.default_full_scan
            }
            ResolverScope::AdditionalPublicCandidate => selection.include_additional_candidates,
            ResolverScope::NetworkLocalCandidate => selection.include_network_local_candidates,
        };

        if !include_profile {
            continue;
        }

        for server in profile.servers {
            let ip = server
                .ip
                .parse::<IpAddr>()
                .map_err(|e| format!("Bad Catalog IP {}: {e}", server.ip))?;

            match profile.scope {
                ResolverScope::GlobalPublicSeed | ResolverScope::AdditionalPublicCandidate => {
                    if !is_public_routable_ip(ip) {
                        return Err(format!(
                            "Catalog refused non-public endpoint {} for {}",
                            server.ip, profile.id
                        ));
                    }
                }
                ResolverScope::NetworkLocalCandidate => {
                    if !is_valid_unicast_candidate(ip) {
                        return Err(format!(
                            "Catalog refused invalid local endpoint {} for {}",
                            server.ip, profile.id
                        ));
                    }
                }
            }

            result.push(ResolverEndpoint {
                endpoint_id: format!("{}:{}", profile.id, server.id),
                profile_id: profile.id.to_string(),
                provider: profile.provider.to_string(),
                variant: profile.variant.to_string(),
                region_label: profile.region_label.to_string(),
                address: server.ip.to_string(),
                port: 53,
                scope: profile.scope,
                filter_class: profile.filter_class,
                privacy_status: profile.privacy_status,
                evidence_status: profile.evidence_status,
                source_reference_for_review: profile
                    .source_reference_for_review
                    .map(str::to_string),
                note: profile.note.to_string(),
            });
        }
    }

    Ok(result)
}

/// برای افزودن DNS دلخواه، IP عددی لازم است؛ hostname عمداً قبول نمی‌شود
/// تا Lookup خود endpoint در نتیجهٔ Benchmark قاطی نشود.
/// Resolver محلی فقط با allow_local_explicitly=true پذیرفته می‌شود.
pub fn custom_endpoint(
    id: &str,
    provider: &str,
    variant: &str,
    ip_text: &str,
    allow_local_explicitly: bool,
) -> Result<ResolverEndpoint, String> {
    if id.trim().is_empty() || provider.trim().is_empty() {
        return Err("Custom endpoint ID and provider name are required".into());
    }

    let ip = ip_text
        .trim()
        .parse::<IpAddr>()
        .map_err(|e| format!("Custom DNS must be a numeric IP address: {e}"))?;

    let scope = if is_public_routable_ip(ip) {
        ResolverScope::AdditionalPublicCandidate
    } else if allow_local_explicitly && is_valid_unicast_candidate(ip) {
        ResolverScope::NetworkLocalCandidate
    } else {
        return Err(
            "This is not a public-routable IP. Explicit local-resolver opt-in is required.".into(),
        );
    };

    Ok(ResolverEndpoint {
        endpoint_id: id.trim().to_string(),
        profile_id: "custom".into(),
        provider: provider.trim().to_string(),
        variant: variant.trim().to_string(),
        region_label: "User provided".into(),
        address: ip.to_string(),
        port: 53,
        scope,
        filter_class: FilterClass::Unknown,
        privacy_status: PrivacyStatus::Unknown,
        evidence_status: EvidenceStatus::UserProvided,
        source_reference_for_review: None,
        note:
            "User-provided endpoint; provider identity and policy are not independently verified."
                .into(),
    })
}

fn is_public_routable_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();

            let carrier_grade_nat = o[0] == 100 && (64..=127).contains(&o[1]);
            let documentation = (o[0] == 192 && o[1] == 0 && o[2] == 2)
                || (o[0] == 198 && o[1] == 51 && o[2] == 100)
                || (o[0] == 203 && o[1] == 0 && o[2] == 113);
            let benchmarking = o[0] == 198 && (o[1] == 18 || o[1] == 19);
            let reserved = o[0] == 0 || o[0] >= 240;

            !v4.is_unspecified()
                && !v4.is_loopback()
                && !v4.is_private()
                && !v4.is_link_local()
                && !v4.is_multicast()
                && !v4.is_broadcast()
                && !carrier_grade_nat
                && !documentation
                && !benchmarking
                && !reserved
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            let global_unicast_prefix = (s[0] & 0xe000) == 0x2000;
            let documentation = s[0] == 0x2001 && s[1] == 0x0db8;

            !v6.is_unspecified()
                && !v6.is_loopback()
                && !v6.is_multicast()
                && !v6.is_unique_local()
                && !v6.is_unicast_link_local()
                && global_unicast_prefix
                && !documentation
        }
    }
}

fn is_valid_unicast_candidate(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => !v4.is_unspecified() && !v4.is_multicast() && !v4.is_broadcast(),
        IpAddr::V6(v6) => !v6.is_unspecified() && !v6.is_multicast(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryType {
    A,
    Aaaa,
}

impl QueryType {
    fn code(self) -> u16 {
        match self {
            Self::A => 1,
            Self::Aaaa => 28,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetEvidence {
    BuiltInDiagnostic,
    OfficialUbisoft {
        official_source_url: String,
        reviewed_at_utc: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProbeTarget {
    pub hostname: String,
    pub evidence: TargetEvidence,
}

impl ProbeTarget {
    pub fn generic(hostname: &str) -> Result<Self, String> {
        Ok(Self {
            hostname: normalize_hostname(hostname)?,
            evidence: TargetEvidence::BuiltInDiagnostic,
        })
    }
}

#[derive(Clone, Debug)]
pub struct VerifiedR6Host {
    pub hostname: String,
    pub official_source_url: String,
    pub reviewed_at_utc: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BenchmarkProfile {
    pub profile_id: String,
    pub label: String,
    pub targets: Vec<ProbeTarget>,
    pub note: String,
}

pub fn global_profile() -> BenchmarkProfile {
    let targets = GLOBAL_TEST_HOSTNAMES
        .iter()
        .map(|hostname| ProbeTarget {
            hostname: (*hostname).to_string(),
            evidence: TargetEvidence::BuiltInDiagnostic,
        })
        .collect();

    BenchmarkProfile {
        profile_id: "global".into(),
        label: "Global DNS — current network".into(),
        targets,
        note: "Measures the selected resolvers from this device and current network. \
               It is not a global measurement from multiple regions."
            .into(),
    }
}

/// هیچ R6 hostname پیش‌فرضی ساخته نمی‌شود.
/// caller باید فقط hostnameهایی را بدهد که واقعاً در سند رسمی Ubisoft پیدا و بازبینی شده‌اند.
pub fn r6_europe_profile(hosts: &[VerifiedR6Host]) -> Result<BenchmarkProfile, String> {
    if hosts.is_empty() {
        return Err("No officially reviewed Ubisoft/R6 DNS-probe hostname is configured.".into());
    }

    let mut targets = Vec::with_capacity(hosts.len());

    for host in hosts {
        let hostname = normalize_hostname(&host.hostname)?;

        if !is_official_ubisoft_source_url(&host.official_source_url) {
            return Err(format!(
                "R6 evidence URL is not on an official ubisoft.com host: {}",
                host.official_source_url
            ));
        }

        if !host.reviewed_at_utc.contains('T') || !host.reviewed_at_utc.ends_with('Z') {
            return Err(
                "R6 hostname review timestamp must be an explicit UTC ISO-8601 value ending in Z."
                    .into(),
            );
        }

        targets.push(ProbeTarget {
            hostname,
            evidence: TargetEvidence::OfficialUbisoft {
                official_source_url: host.official_source_url.clone(),
                reviewed_at_utc: host.reviewed_at_utc.clone(),
            },
        });
    }

    Ok(BenchmarkProfile {
        profile_id: "r6_europe".into(),
        label: "Rainbow Six Europe — DNS diagnostic only".into(),
        targets,
        note: R6_EU_PROFILE_NOTE.into(),
    })
}

fn is_official_ubisoft_source_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };

    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }

    let host = authority
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();

    host == "ubisoft.com" || host.ends_with(".ubisoft.com")
}

fn normalize_hostname(input: &str) -> Result<String, String> {
    let input = input.trim();

    if input.is_empty() || !input.is_ascii() {
        return Err("Hostname must be a non-empty ASCII name".into());
    }

    let without_one_trailing_dot = input.strip_suffix('.').unwrap_or(input);

    if without_one_trailing_dot.ends_with('.') {
        return Err("Hostname has more than one trailing dot".into());
    }

    if without_one_trailing_dot.len() > 253 {
        return Err("Hostname is too long".into());
    }

    let mut normalized = without_one_trailing_dot.to_ascii_lowercase();

    for label in normalized.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err("Hostname contains an empty or overlong label".into());
        }

        if label.starts_with('-') || label.ends_with('-') {
            return Err("Hostname labels cannot start or end with '-'".into());
        }

        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("Hostname contains an unsupported character".into());
        }
    }

    if normalized.len() > 253 {
        return Err("Hostname is too long".into());
    }

    normalized.shrink_to_fit();
    Ok(normalized)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DnsTransportMode {
    UdpWithTcpFallback,
    TcpOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportUsed {
    Udp,
    TcpFallback,
    TcpDirect,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProbeOutcome {
    NoError {
        answer_count: u16,
        matching_answer_count: u16,
    },
    NxDomain,
    ServFail,
    Refused,
    OtherRcode {
        rcode: u8,
    },
    Timeout,
    NetworkUnavailable {
        message: String,
    },
    TransportError {
        message: String,
    },
    InvalidResponse {
        message: String,
    },
}

impl ProbeOutcome {
    fn is_valid_dns_response(&self) -> bool {
        matches!(
            self,
            Self::NoError { .. }
                | Self::NxDomain
                | Self::ServFail
                | Self::Refused
                | Self::OtherRcode { .. }
        )
    }

    fn is_network_unavailable(&self) -> bool {
        matches!(self, Self::NetworkUnavailable { .. })
    }

    fn is_noerror(&self) -> bool {
        matches!(self, Self::NoError { .. })
    }

    fn has_requested_answer(&self) -> bool {
        matches!(
            self,
            Self::NoError {
                matching_answer_count,
                ..
            } if *matching_answer_count > 0
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProbeSample {
    pub round: u8,
    pub hostname: String,
    pub query_type: QueryType,
    pub elapsed_ms: f64,
    pub transport_used: Option<TransportUsed>,
    pub outcome: ProbeOutcome,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BenchmarkStats {
    pub scheduled: usize,
    pub attempted: usize,
    pub network_unavailable: usize,

    pub valid_dns_responses: usize,
    pub noerror_responses: usize,
    pub positive_answers: usize,
    pub nxdomain: usize,
    pub servfail: usize,
    pub refused: usize,
    pub other_rcode: usize,
    pub timeouts: usize,
    pub transport_errors: usize,
    pub invalid_responses: usize,

    /// هر پاسخ DNS معتبر / تلاش‌های قابل اجرا.
    pub response_rate_pct: Option<f64>,

    /// NOERROR، شامل NODATA، تقسیم بر تلاش‌های قابل اجرا.
    pub noerror_rate_pct: Option<f64>,

    /// پاسخ NOERROR دارای A/AAAA مورد درخواست تقسیم بر تلاش‌ها.
    /// این معیار برای AAAA به‌تنهایی می‌تواند از نبودن AAAA در یک hostname کم شود.
    pub positive_answer_rate_pct: Option<f64>,

    pub timeout_rate_pct: Option<f64>,

    /// Latency هر پاسخ DNS معتبر، از جمله NXDOMAIN/SERVFAIL.
    pub average_response_ms: Option<f64>,
    pub median_response_ms: Option<f64>,
    pub p95_response_ms: Option<f64>,

    /// Median Absolute Deviation؛ مقدار کمتر یعنی پراکندگی کمتر.
    pub response_mad_ms: Option<f64>,

    /// شاخص توضیح‌پذیر: 100 * clamp(1 - MAD / Median, 0, 1).
    pub stability_pct: Option<f64>,

    /// Latency پاسخ‌هایی که رکورد A/AAAA مورد درخواست داشتند.
    pub average_positive_answer_ms: Option<f64>,
    pub median_positive_answer_ms: Option<f64>,

    pub eligible_for_shortlist: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EndpointReport {
    pub benchmark_profile_id: String,
    pub endpoint_id: String,
    pub profile_id: String,
    pub provider: String,
    pub variant: String,
    pub region_label: String,
    pub address: String,
    pub port: u16,
    pub filter_class: FilterClass,
    pub evidence_status: EvidenceStatus,
    pub privacy_status: PrivacyStatus,
    pub source_reference_for_review: Option<String>,
    pub note: String,
    pub measured_at_unix_secs: u64,
    pub samples: Vec<ProbeSample>,
    pub stats: BenchmarkStats,
}

#[derive(Clone, Copy, Debug)]
pub struct BenchmarkConfig {
    pub rounds: u8,
    pub timeout_ms: u64,
    pub concurrency: usize,
    pub include_aaaa: bool,
    pub transport_mode: DnsTransportMode,
    pub allow_local_resolvers: bool,
    pub min_attempts_for_shortlist: usize,
    pub min_response_rate_pct: f64,
    pub min_noerror_rate_pct: f64,
    pub max_timeout_rate_pct: f64,
}

impl Default for BenchmarkConfig {
    fn default() -> Self {
        Self {
            rounds: 2,
            timeout_ms: 1_500,
            concurrency: 4,
            include_aaaa: true,
            transport_mode: DnsTransportMode::UdpWithTcpFallback,
            allow_local_resolvers: false,
            min_attempts_for_shortlist: 10,
            min_response_rate_pct: 95.0,
            min_noerror_rate_pct: 90.0,
            max_timeout_rate_pct: 5.0,
        }
    }
}

impl BenchmarkConfig {
    fn normalized(self) -> Self {
        Self {
            rounds: self.rounds.clamp(1, 10),
            timeout_ms: self.timeout_ms.clamp(250, 5_000),
            concurrency: self.concurrency.clamp(1, 8),
            include_aaaa: self.include_aaaa,
            transport_mode: self.transport_mode,
            allow_local_resolvers: self.allow_local_resolvers,
            min_attempts_for_shortlist: self.min_attempts_for_shortlist.max(1),
            min_response_rate_pct: self.min_response_rate_pct.clamp(0.0, 100.0),
            min_noerror_rate_pct: self.min_noerror_rate_pct.clamp(0.0, 100.0),
            max_timeout_rate_pct: self.max_timeout_rate_pct.clamp(0.0, 100.0),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BenchmarkProgress {
    pub benchmark_profile_id: String,
    pub endpoint_id: String,
    pub completed_samples: usize,
    pub total_samples: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BenchmarkRun {
    pub benchmark_profile_id: String,
    pub started_at_unix_secs: u64,
    pub completed_samples: usize,
    pub total_samples: usize,
    pub cancelled: bool,
    pub worker_errors: Vec<String>,
    pub reports: Vec<EndpointReport>,
}

pub async fn run_benchmark(
    profile: &BenchmarkProfile,
    endpoints: Vec<ResolverEndpoint>,
    config: BenchmarkConfig,
    cancel: Arc<AtomicBool>,
    progress_tx: Option<mpsc::Sender<BenchmarkProgress>>,
) -> Result<BenchmarkRun, String> {
    let config = config.normalized();

    if endpoints.is_empty() {
        return Err("No DNS endpoints were selected".into());
    }

    if profile.targets.is_empty() {
        return Err("Benchmark profile has no targets".into());
    }

    let mut targets = Vec::with_capacity(profile.targets.len());

    for original in &profile.targets {
        let mut target = original.clone();
        target.hostname = normalize_hostname(&target.hostname)?;

        if profile.profile_id == "r6_europe" {
            match &target.evidence {
                TargetEvidence::OfficialUbisoft {
                    official_source_url,
                    reviewed_at_utc,
                } if is_official_ubisoft_source_url(official_source_url)
                    && reviewed_at_utc.contains('T')
                    && reviewed_at_utc.ends_with('Z') => {}
                _ => {
                    return Err(
                        "R6 profile contains a target without reviewed official Ubisoft evidence."
                            .into(),
                    );
                }
            }
        }

        targets.push(target);
    }

    for endpoint in &endpoints {
        if endpoint.port != 53 {
            return Err(format!(
                "Only classic DNS port 53 is implemented; {} has port {}",
                endpoint.endpoint_id, endpoint.port
            ));
        }

        let ip = endpoint
            .address
            .parse::<IpAddr>()
            .map_err(|e| format!("Invalid IP for {}: {e}", endpoint.endpoint_id))?;

        match endpoint.scope {
            ResolverScope::NetworkLocalCandidate => {
                if !config.allow_local_resolvers {
                    return Err(format!(
                        "Local resolver {} requires explicit allow_local_resolvers=true",
                        endpoint.endpoint_id
                    ));
                }

                if !is_valid_unicast_candidate(ip) {
                    return Err(format!(
                        "Invalid local resolver address for {}",
                        endpoint.endpoint_id
                    ));
                }
            }
            ResolverScope::GlobalPublicSeed | ResolverScope::AdditionalPublicCandidate => {
                if !is_public_routable_ip(ip) {
                    return Err(format!(
                        "Non-public endpoint refused for {}",
                        endpoint.endpoint_id
                    ));
                }
            }
        }
    }

    let query_type_count = if config.include_aaaa { 2 } else { 1 };
    let total_samples = endpoints
        .len()
        .saturating_mul(targets.len())
        .saturating_mul(query_type_count)
        .saturating_mul(config.rounds as usize);

    let semaphore = Arc::new(Semaphore::new(config.concurrency));
    let completed = Arc::new(AtomicUsize::new(0));
    let started_at_unix_secs = unix_time_secs();

    let mut workers = JoinSet::new();

    for endpoint in endpoints {
        let semaphore = Arc::clone(&semaphore);
        let cancel = Arc::clone(&cancel);
        let completed = Arc::clone(&completed);
        let targets = targets.clone();
        let progress_tx = progress_tx.clone();
        let config = config;
        let benchmark_profile_id = profile.profile_id.clone();
        let total_samples = total_samples;

        workers.spawn(async move {
            let _permit = semaphore
                .acquire_owned()
                .await
                .map_err(|e| format!("Benchmark semaphore closed: {e}"))?;

            let report = benchmark_one_endpoint(
                benchmark_profile_id,
                endpoint,
                targets,
                config,
                cancel,
                completed,
                total_samples,
                progress_tx,
            )
            .await;

            Ok::<EndpointReport, String>(report)
        });
    }

    let mut reports = Vec::new();
    let mut worker_errors = Vec::new();

    while let Some(join_result) = workers.join_next().await {
        match join_result {
            Ok(Ok(report)) => reports.push(report),
            Ok(Err(error)) => worker_errors.push(error),
            Err(error) => worker_errors.push(format!("Benchmark worker failed: {error}")),
        }
    }

    reports.sort_by(|a, b| a.endpoint_id.cmp(&b.endpoint_id));

    Ok(BenchmarkRun {
        benchmark_profile_id: profile.profile_id.clone(),
        started_at_unix_secs,
        completed_samples: completed.load(AtomicOrdering::Relaxed),
        total_samples,
        cancelled: cancel.load(AtomicOrdering::Relaxed),
        worker_errors,
        reports,
    })
}

async fn benchmark_one_endpoint(
    benchmark_profile_id: String,
    endpoint: ResolverEndpoint,
    targets: Vec<ProbeTarget>,
    config: BenchmarkConfig,
    cancel: Arc<AtomicBool>,
    completed: Arc<AtomicUsize>,
    total_samples: usize,
    progress_tx: Option<mpsc::Sender<BenchmarkProgress>>,
) -> EndpointReport {
    let query_types = if config.include_aaaa {
        vec![QueryType::A, QueryType::Aaaa]
    } else {
        vec![QueryType::A]
    };

    let timeout_duration = Duration::from_millis(config.timeout_ms);
    let mut samples = Vec::new();

    'rounds: for round in 1..=config.rounds {
        for target in &targets {
            for query_type in &query_types {
                if cancel.load(AtomicOrdering::Relaxed) {
                    break 'rounds;
                }

                let sample = probe_one(
                    &endpoint,
                    target,
                    *query_type,
                    round,
                    config.transport_mode,
                    timeout_duration,
                )
                .await;

                samples.push(sample);

                let done = completed.fetch_add(1, AtomicOrdering::Relaxed) + 1;

                if let Some(tx) = &progress_tx {
                    // UI channel must be bounded. Dropped progress events are acceptable;
                    // dropping a progress event must never block the telemetry worker.
                    let _ = tx.try_send(BenchmarkProgress {
                        benchmark_profile_id: benchmark_profile_id.clone(),
                        endpoint_id: endpoint.endpoint_id.clone(),
                        completed_samples: done,
                        total_samples,
                    });
                }
            }
        }
    }

    let stats = calculate_stats(&samples, config);

    EndpointReport {
        benchmark_profile_id,
        endpoint_id: endpoint.endpoint_id,
        profile_id: endpoint.profile_id,
        provider: endpoint.provider,
        variant: endpoint.variant,
        region_label: endpoint.region_label,
        address: endpoint.address,
        port: endpoint.port,
        filter_class: endpoint.filter_class,
        evidence_status: endpoint.evidence_status,
        privacy_status: endpoint.privacy_status,
        source_reference_for_review: endpoint.source_reference_for_review,
        note: endpoint.note,
        measured_at_unix_secs: unix_time_secs(),
        samples,
        stats,
    }
}

async fn probe_one(
    endpoint: &ResolverEndpoint,
    target: &ProbeTarget,
    query_type: QueryType,
    round: u8,
    transport_mode: DnsTransportMode,
    timeout_duration: Duration,
) -> ProbeSample {
    let id = random::<u16>();

    let query = match build_dns_query(id, &target.hostname, query_type) {
        Ok(query) => query,
        Err(message) => {
            return ProbeSample {
                round,
                hostname: target.hostname.clone(),
                query_type,
                elapsed_ms: 0.0,
                transport_used: None,
                outcome: ProbeOutcome::InvalidResponse { message },
            };
        }
    };

    let started = Instant::now();

    let exchange = timeout(
        timeout_duration,
        exchange_dns(
            endpoint,
            &query,
            id,
            &target.hostname,
            query_type,
            transport_mode,
        ),
    )
    .await;

    let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;

    match exchange {
        Err(_) => ProbeSample {
            round,
            hostname: target.hostname.clone(),
            query_type,
            elapsed_ms,
            transport_used: None,
            outcome: ProbeOutcome::Timeout,
        },
        Ok(Ok((response, transport_used))) => ProbeSample {
            round,
            hostname: target.hostname.clone(),
            query_type,
            elapsed_ms,
            transport_used: Some(transport_used),
            outcome: outcome_from_rcode(
                response.rcode,
                response.answer_count,
                response.matching_answer_count,
            ),
        },
        Ok(Err(ProbeFailure::NetworkUnavailable(message))) => ProbeSample {
            round,
            hostname: target.hostname.clone(),
            query_type,
            elapsed_ms,
            transport_used: None,
            outcome: ProbeOutcome::NetworkUnavailable { message },
        },
        Ok(Err(ProbeFailure::Transport(message))) => ProbeSample {
            round,
            hostname: target.hostname.clone(),
            query_type,
            elapsed_ms,
            transport_used: None,
            outcome: ProbeOutcome::TransportError { message },
        },
        Ok(Err(ProbeFailure::Invalid(message))) => ProbeSample {
            round,
            hostname: target.hostname.clone(),
            query_type,
            elapsed_ms,
            transport_used: None,
            outcome: ProbeOutcome::InvalidResponse { message },
        },
    }
}

#[derive(Debug)]
enum ProbeFailure {
    NetworkUnavailable(String),
    Transport(String),
    Invalid(String),
}

#[derive(Clone, Copy, Debug)]
struct ParsedDnsResponse {
    truncated: bool,
    rcode: u8,
    answer_count: u16,
    matching_answer_count: u16,
}

async fn exchange_dns(
    endpoint: &ResolverEndpoint,
    query: &[u8],
    id: u16,
    hostname: &str,
    query_type: QueryType,
    mode: DnsTransportMode,
) -> Result<(ParsedDnsResponse, TransportUsed), ProbeFailure> {
    let address = endpoint.socket_addr().map_err(ProbeFailure::Invalid)?;

    match mode {
        DnsTransportMode::TcpOnly => {
            let response = exchange_over_tcp(address, query, id, hostname, query_type).await?;
            Ok((response, TransportUsed::TcpDirect))
        }
        DnsTransportMode::UdpWithTcpFallback => {
            let local_address = if address.is_ipv4() {
                SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)
            } else {
                SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0)
            };

            let socket = UdpSocket::bind(local_address)
                .await
                .map_err(classify_io_error)?;

            socket.connect(address).await.map_err(classify_io_error)?;

            socket.send(query).await.map_err(classify_io_error)?;

            // Maximum DNS-over-UDP packet size; benchmark concurrency is bounded.
            let mut buffer = vec![0u8; 65_535];
            let received = socket.recv(&mut buffer).await.map_err(classify_io_error)?;

            let udp_response = parse_dns_response(&buffer[..received], id, hostname, query_type)
                .map_err(ProbeFailure::Invalid)?;

            if udp_response.truncated {
                let tcp_response =
                    exchange_over_tcp(address, query, id, hostname, query_type).await?;

                if tcp_response.truncated {
                    return Err(ProbeFailure::Invalid(
                        "TCP DNS response was also marked truncated".into(),
                    ));
                }

                Ok((tcp_response, TransportUsed::TcpFallback))
            } else {
                Ok((udp_response, TransportUsed::Udp))
            }
        }
    }
}

async fn exchange_over_tcp(
    address: SocketAddr,
    query: &[u8],
    id: u16,
    hostname: &str,
    query_type: QueryType,
) -> Result<ParsedDnsResponse, ProbeFailure> {
    let query_length = u16::try_from(query.len()).map_err(|_| {
        ProbeFailure::Invalid("DNS query is larger than the TCP framing limit".into())
    })?;

    let mut stream = TcpStream::connect(address)
        .await
        .map_err(classify_io_error)?;

    stream
        .write_all(&query_length.to_be_bytes())
        .await
        .map_err(classify_io_error)?;

    stream.write_all(query).await.map_err(classify_io_error)?;

    let mut length_bytes = [0u8; 2];
    stream
        .read_exact(&mut length_bytes)
        .await
        .map_err(classify_io_error)?;

    let response_length = u16::from_be_bytes(length_bytes) as usize;

    if response_length < 12 {
        return Err(ProbeFailure::Invalid(
            "TCP DNS response is shorter than the DNS header".into(),
        ));
    }

    let mut response = vec![0u8; response_length];
    stream
        .read_exact(&mut response)
        .await
        .map_err(classify_io_error)?;

    let parsed =
        parse_dns_response(&response, id, hostname, query_type).map_err(ProbeFailure::Invalid)?;

    if parsed.truncated {
        return Err(ProbeFailure::Invalid(
            "TCP DNS response is marked truncated".into(),
        ));
    }

    Ok(parsed)
}

fn classify_io_error(error: std::io::Error) -> ProbeFailure {
    use std::io::ErrorKind;

    match error.kind() {
        ErrorKind::AddrNotAvailable | ErrorKind::NetworkUnreachable | ErrorKind::NotConnected => {
            ProbeFailure::NetworkUnavailable(error.to_string())
        }
        _ => ProbeFailure::Transport(error.to_string()),
    }
}

fn build_dns_query(id: u16, hostname: &str, query_type: QueryType) -> Result<Vec<u8>, String> {
    let hostname = normalize_hostname(hostname)?;
    let mut packet = vec![0u8; 12];

    packet[0..2].copy_from_slice(&id.to_be_bytes());
    packet[2..4].copy_from_slice(&0x0100u16.to_be_bytes()); // RD=1
    packet[4..6].copy_from_slice(&1u16.to_be_bytes()); // QDCOUNT=1

    for label in hostname.split('.') {
        let label_bytes = label.as_bytes();

        if label_bytes.is_empty() || label_bytes.len() > 63 {
            return Err("Invalid DNS label length".into());
        }

        packet.push(label_bytes.len() as u8);
        packet.extend_from_slice(label_bytes);
    }

    packet.push(0); // QNAME terminator
    packet.extend_from_slice(&query_type.code().to_be_bytes());
    packet.extend_from_slice(&1u16.to_be_bytes()); // QCLASS=IN

    Ok(packet)
}

#[derive(Clone, Copy, Debug)]
struct DnsHeader {
    truncated: bool,
    rcode: u8,
    question_count: u16,
    answer_count: u16,
    authority_count: u16,
    additional_count: u16,
}

fn parse_dns_header(packet: &[u8], expected_id: u16) -> Result<DnsHeader, String> {
    if packet.len() < 12 {
        return Err("DNS response is shorter than its header".into());
    }

    let id = read_u16(packet, 0)?;
    if id != expected_id {
        return Err("DNS transaction ID does not match the query".into());
    }

    let flags = read_u16(packet, 2)?;

    if flags & 0x8000 == 0 {
        return Err("Packet is not marked as a DNS response".into());
    }

    let opcode = (flags >> 11) & 0x0f;
    if opcode != 0 {
        return Err("Unexpected DNS opcode".into());
    }

    // The reserved Z bit must be zero. AD/CD bits are allowed.
    if flags & 0x0040 != 0 {
        return Err("Reserved DNS header bit is set".into());
    }

    Ok(DnsHeader {
        truncated: flags & 0x0200 != 0,
        rcode: (flags & 0x000f) as u8,
        question_count: read_u16(packet, 4)?,
        answer_count: read_u16(packet, 6)?,
        authority_count: read_u16(packet, 8)?,
        additional_count: read_u16(packet, 10)?,
    })
}

fn parse_dns_response(
    packet: &[u8],
    expected_id: u16,
    expected_hostname: &str,
    expected_type: QueryType,
) -> Result<ParsedDnsResponse, String> {
    let header = parse_dns_header(packet, expected_id)?;

    // A truncated UDP packet may not contain a complete question section.
    // The caller will retry it over TCP.
    if header.truncated {
        return Ok(ParsedDnsResponse {
            truncated: true,
            rcode: header.rcode,
            answer_count: header.answer_count,
            matching_answer_count: 0,
        });
    }

    if header.question_count != 1 {
        return Err("Expected exactly one echoed DNS question".into());
    }

    let expected_hostname = normalize_hostname(expected_hostname)?;
    let (question_name, mut offset) = decode_dns_name(packet, 12)?;

    if question_name != expected_hostname {
        return Err("DNS response question name does not match the query".into());
    }

    let question_type = read_u16(packet, offset)?;
    let question_class = read_u16(packet, offset + 2)?;

    if question_type != expected_type.code() || question_class != 1 {
        return Err("DNS response question type/class does not match the query".into());
    }

    offset += 4;

    let mut matching_answer_count = 0u16;

    for _ in 0..header.answer_count {
        let rr = read_resource_record(packet, offset)?;
        offset = rr.next_offset;

        if rr.class == 1 && rr.record_type == expected_type.code() {
            match expected_type {
                QueryType::A if rr.data_length != 4 => {
                    return Err("A record has an invalid RDATA length".into());
                }
                QueryType::Aaaa if rr.data_length != 16 => {
                    return Err("AAAA record has an invalid RDATA length".into());
                }
                _ => {}
            }

            matching_answer_count = matching_answer_count.saturating_add(1);
        }
    }

    for _ in 0..header.authority_count {
        offset = read_resource_record(packet, offset)?.next_offset;
    }

    for _ in 0..header.additional_count {
        offset = read_resource_record(packet, offset)?.next_offset;
    }

    if offset != packet.len() {
        return Err("DNS response contains unparsed trailing bytes".into());
    }

    Ok(ParsedDnsResponse {
        truncated: false,
        rcode: header.rcode,
        answer_count: header.answer_count,
        matching_answer_count,
    })
}

#[derive(Clone, Copy, Debug)]
struct ResourceRecord {
    record_type: u16,
    class: u16,
    data_length: u16,
    next_offset: usize,
}

fn read_resource_record(packet: &[u8], start: usize) -> Result<ResourceRecord, String> {
    let (_owner_name, owner_end) = decode_dns_name(packet, start)?;

    let fixed_end = owner_end
        .checked_add(10)
        .ok_or_else(|| "DNS resource-record offset overflow".to_string())?;

    if fixed_end > packet.len() {
        return Err("DNS resource-record header is incomplete".into());
    }

    let record_type = read_u16(packet, owner_end)?;
    let class = read_u16(packet, owner_end + 2)?;
    let data_length = read_u16(packet, owner_end + 8)?;

    let next_offset = fixed_end
        .checked_add(data_length as usize)
        .ok_or_else(|| "DNS resource-record length overflow".to_string())?;

    if next_offset > packet.len() {
        return Err("DNS resource-record data is incomplete".into());
    }

    Ok(ResourceRecord {
        record_type,
        class,
        data_length,
        next_offset,
    })
}

fn decode_dns_name(packet: &[u8], start: usize) -> Result<(String, usize), String> {
    let mut cursor = start;
    let mut return_offset = None;
    let mut labels = Vec::<String>::new();
    let mut expanded_length = 0usize;
    let mut pointer_jumps = 0usize;

    loop {
        if cursor >= packet.len() {
            return Err("DNS name extends past the packet".into());
        }

        let length = packet[cursor];

        if length == 0 {
            let consumed_end = return_offset.unwrap_or(cursor + 1);
            return Ok((labels.join("."), consumed_end));
        }

        if length & 0xc0 == 0xc0 {
            if cursor + 1 >= packet.len() {
                return Err("DNS compression pointer is incomplete".into());
            }

            let pointer = (((length & 0x3f) as usize) << 8) | packet[cursor + 1] as usize;

            if pointer >= packet.len() {
                return Err("DNS compression pointer is out of bounds".into());
            }

            if return_offset.is_none() {
                return_offset = Some(cursor + 2);
            }

            pointer_jumps += 1;
            if pointer_jumps > 32 {
                return Err("DNS compression pointer loop detected".into());
            }

            cursor = pointer;
            continue;
        }

        if length & 0xc0 != 0 {
            return Err("Invalid DNS label encoding".into());
        }

        let label_length = length as usize;
        if label_length > 63 {
            return Err("DNS label is too long".into());
        }

        let label_start = cursor + 1;
        let label_end = label_start
            .checked_add(label_length)
            .ok_or_else(|| "DNS label offset overflow".to_string())?;

        let label_bytes = packet
            .get(label_start..label_end)
            .ok_or_else(|| "DNS label extends past the packet".to_string())?;

        if !label_bytes.is_ascii() {
            return Err("Non-ASCII DNS label is unsupported by this benchmark".into());
        }

        expanded_length = expanded_length
            .saturating_add(label_length)
            .saturating_add(if labels.is_empty() { 0 } else { 1 });

        if expanded_length > 253 {
            return Err("Expanded DNS name is too long".into());
        }

        let label = std::str::from_utf8(label_bytes)
            .map_err(|e| format!("Invalid DNS label encoding: {e}"))?
            .to_ascii_lowercase();

        labels.push(label);
        cursor = label_end;
    }
}

fn read_u16(packet: &[u8], offset: usize) -> Result<u16, String> {
    let end = offset
        .checked_add(2)
        .ok_or_else(|| "DNS offset overflow".to_string())?;

    let bytes = packet
        .get(offset..end)
        .ok_or_else(|| "Unexpected end of DNS packet".to_string())?;

    Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn outcome_from_rcode(rcode: u8, answer_count: u16, matching_answer_count: u16) -> ProbeOutcome {
    match rcode {
        0 => ProbeOutcome::NoError {
            answer_count,
            matching_answer_count,
        },
        2 => ProbeOutcome::ServFail,
        3 => ProbeOutcome::NxDomain,
        5 => ProbeOutcome::Refused,
        other => ProbeOutcome::OtherRcode { rcode: other },
    }
}

fn calculate_stats(samples: &[ProbeSample], config: BenchmarkConfig) -> BenchmarkStats {
    let scheduled = samples.len();

    let network_unavailable = samples
        .iter()
        .filter(|sample| sample.outcome.is_network_unavailable())
        .count();

    // نبودن IPv6 route، Resolver را خراب نمی‌کند و از denominator حذف می‌شود.
    let attempted = scheduled.saturating_sub(network_unavailable);

    let mut valid_dns_responses = 0usize;
    let mut noerror_responses = 0usize;
    let mut positive_answers = 0usize;
    let mut nxdomain = 0usize;
    let mut servfail = 0usize;
    let mut refused = 0usize;
    let mut other_rcode = 0usize;
    let mut timeouts = 0usize;
    let mut transport_errors = 0usize;
    let mut invalid_responses = 0usize;

    let mut response_latencies = Vec::<f64>::new();
    let mut positive_answer_latencies = Vec::<f64>::new();

    for sample in samples {
        if sample.outcome.is_valid_dns_response() {
            valid_dns_responses += 1;
            response_latencies.push(sample.elapsed_ms);
        }

        if sample.outcome.is_noerror() {
            noerror_responses += 1;
        }

        if sample.outcome.has_requested_answer() {
            positive_answers += 1;
            positive_answer_latencies.push(sample.elapsed_ms);
        }

        match &sample.outcome {
            ProbeOutcome::NoError { .. } => {}
            ProbeOutcome::NxDomain => nxdomain += 1,
            ProbeOutcome::ServFail => servfail += 1,
            ProbeOutcome::Refused => refused += 1,
            ProbeOutcome::OtherRcode { .. } => other_rcode += 1,
            ProbeOutcome::Timeout => timeouts += 1,
            ProbeOutcome::NetworkUnavailable { .. } => {}
            ProbeOutcome::TransportError { .. } => transport_errors += 1,
            ProbeOutcome::InvalidResponse { .. } => invalid_responses += 1,
        }
    }

    response_latencies.sort_by(f64::total_cmp);
    positive_answer_latencies.sort_by(f64::total_cmp);

    let response_rate_pct = percentage(valid_dns_responses, attempted);
    let noerror_rate_pct = percentage(noerror_responses, attempted);
    let positive_answer_rate_pct = percentage(positive_answers, attempted);
    let timeout_rate_pct = percentage(timeouts, attempted);

    let average_response_ms = mean(&response_latencies);
    let median_response_ms = median_sorted(&response_latencies);
    let p95_response_ms = percentile_nearest_rank(&response_latencies, 0.95);

    let response_mad_ms = median_response_ms.map(|median_value| {
        let mut deviations: Vec<f64> = response_latencies
            .iter()
            .map(|value| (value - median_value).abs())
            .collect();

        deviations.sort_by(f64::total_cmp);
        median_sorted(&deviations).unwrap_or(0.0)
    });

    let stability_pct = match (median_response_ms, response_mad_ms) {
        (Some(median_value), Some(mad_value)) => Some(stability_from_mad(median_value, mad_value)),
        _ => None,
    };

    let response_ok = response_rate_pct
        .map(|value| value >= config.min_response_rate_pct)
        .unwrap_or(false);

    let noerror_ok = noerror_rate_pct
        .map(|value| value >= config.min_noerror_rate_pct)
        .unwrap_or(false);

    let timeout_ok = timeout_rate_pct
        .map(|value| value <= config.max_timeout_rate_pct)
        .unwrap_or(false);

    let eligible_for_shortlist =
        attempted >= config.min_attempts_for_shortlist && response_ok && noerror_ok && timeout_ok;

    BenchmarkStats {
        scheduled,
        attempted,
        network_unavailable,
        valid_dns_responses,
        noerror_responses,
        positive_answers,
        nxdomain,
        servfail,
        refused,
        other_rcode,
        timeouts,
        transport_errors,
        invalid_responses,
        response_rate_pct,
        noerror_rate_pct,
        positive_answer_rate_pct,
        timeout_rate_pct,
        average_response_ms,
        median_response_ms,
        p95_response_ms,
        response_mad_ms,
        stability_pct,
        average_positive_answer_ms: mean(&positive_answer_latencies),
        median_positive_answer_ms: median_sorted(&positive_answer_latencies),
        eligible_for_shortlist,
    }
}

fn percentage(count: usize, total: usize) -> Option<f64> {
    if total == 0 {
        None
    } else {
        Some(count as f64 * 100.0 / total as f64)
    }
}

fn mean(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        None
    } else {
        Some(values.iter().sum::<f64>() / values.len() as f64)
    }
}

fn median_sorted(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }

    let middle = values.len() / 2;

    if values.len() % 2 == 0 {
        Some((values[middle - 1] + values[middle]) / 2.0)
    } else {
        Some(values[middle])
    }
}

fn percentile_nearest_rank(values_sorted: &[f64], percentile: f64) -> Option<f64> {
    if values_sorted.is_empty() {
        return None;
    }

    let rank = (percentile * values_sorted.len() as f64).ceil() as usize;
    let index = rank.saturating_sub(1).min(values_sorted.len() - 1);

    Some(values_sorted[index])
}

fn stability_from_mad(median_value: f64, mad_value: f64) -> f64 {
    if median_value <= f64::EPSILON {
        return if mad_value <= f64::EPSILON {
            100.0
        } else {
            0.0
        };
    }

    (1.0 - (mad_value / median_value).clamp(0.0, 1.0)) * 100.0
}

pub(crate) fn compare_report_quality(a: &EndpointReport, b: &EndpointReport) -> Ordering {
    b.stats
        .eligible_for_shortlist
        .cmp(&a.stats.eligible_for_shortlist)
        .then_with(|| {
            b.stats
                .response_rate_pct
                .unwrap_or(0.0)
                .total_cmp(&a.stats.response_rate_pct.unwrap_or(0.0))
        })
        .then_with(|| {
            b.stats
                .noerror_rate_pct
                .unwrap_or(0.0)
                .total_cmp(&a.stats.noerror_rate_pct.unwrap_or(0.0))
        })
        .then_with(|| {
            a.stats
                .timeout_rate_pct
                .unwrap_or(100.0)
                .total_cmp(&b.stats.timeout_rate_pct.unwrap_or(100.0))
        })
        .then_with(|| {
            a.stats
                .p95_response_ms
                .unwrap_or(f64::INFINITY)
                .total_cmp(&b.stats.p95_response_ms.unwrap_or(f64::INFINITY))
        })
        .then_with(|| {
            a.stats
                .median_response_ms
                .unwrap_or(f64::INFINITY)
                .total_cmp(&b.stats.median_response_ms.unwrap_or(f64::INFINITY))
        })
        .then_with(|| {
            b.stats
                .stability_pct
                .unwrap_or(0.0)
                .total_cmp(&a.stats.stability_pct.unwrap_or(0.0))
        })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CandidateShortlist {
    pub schema_version: u32,
    pub benchmark_profile_id: String,
    pub filter_class: FilterClass,
    pub catalog_revision: String,
    pub saved_at_unix_secs: u64,

    /// فقط IDها ذخیره می‌شوند؛ Latency قدیمی هرگز به‌عنوان نتیجهٔ زنده نمایش داده نشود.
    pub endpoint_ids: Vec<String>,
}

pub const SHORTLIST_MAX_AGE_SECS: u64 = 14 * 24 * 60 * 60;

pub fn build_shortlists(
    benchmark_profile_id: &str,
    reports: &[EndpointReport],
    pinned_endpoint_ids: &[String],
    saved_at_unix_secs: u64,
    limit_per_filter_class: usize,
) -> Vec<CandidateShortlist> {
    let filter_classes = [
        FilterClass::Standard,
        FilterClass::Security,
        FilterClass::Family,
        FilterClass::AdsAndTrackers,
        FilterClass::Configurable,
        FilterClass::Unknown,
    ];

    let pinned: HashSet<&str> = pinned_endpoint_ids.iter().map(String::as_str).collect();
    let mut shortlists = Vec::new();

    for filter_class in filter_classes {
        let mut candidates: Vec<&EndpointReport> = reports
            .iter()
            .filter(|report| {
                report.benchmark_profile_id == benchmark_profile_id
                    && report.filter_class == filter_class
                    && report.stats.eligible_for_shortlist
            })
            .collect();

        candidates.sort_by(|a, b| compare_report_quality(a, b));

        let mut endpoint_ids = Vec::new();
        let mut seen = HashSet::new();

        for report in candidates.iter().take(limit_per_filter_class) {
            if seen.insert(report.endpoint_id.clone()) {
                endpoint_ids.push(report.endpoint_id.clone());
            }
        }

        // Pinشده‌ها در همان گروه فیلتر نگه داشته می‌شوند، حتی اگر این دور نتیجهٔ ضعیفی داشتند.
        for report in reports.iter().filter(|report| {
            report.benchmark_profile_id == benchmark_profile_id
                && report.filter_class == filter_class
                && pinned.contains(report.endpoint_id.as_str())
        }) {
            if seen.insert(report.endpoint_id.clone()) {
                endpoint_ids.push(report.endpoint_id.clone());
            }
        }

        if !endpoint_ids.is_empty() {
            shortlists.push(CandidateShortlist {
                schema_version: 1,
                benchmark_profile_id: benchmark_profile_id.to_string(),
                filter_class,
                catalog_revision: DNS_CATALOG_REVISION.to_string(),
                saved_at_unix_secs,
                endpoint_ids,
            });
        }
    }

    shortlists
}

#[derive(Clone, Debug)]
pub struct QuickRetestPlan {
    pub endpoints: Vec<ResolverEndpoint>,
    pub shortlist_was_usable: bool,
    pub full_scan_recommended: bool,
    pub missing_endpoint_ids: Vec<String>,
}

pub fn select_quick_retest(
    catalog_endpoints: &[ResolverEndpoint],
    shortlist: Option<&CandidateShortlist>,
    benchmark_profile_id: &str,
    filter_class: FilterClass,
    pinned_endpoint_ids: &[String],
    current_catalog_revision: &str,
    now_unix_secs: u64,
    max_age_secs: u64,
) -> QuickRetestPlan {
    let shortlist_is_usable = shortlist
        .map(|saved| {
            let age_is_valid = now_unix_secs >= saved.saved_at_unix_secs
                && now_unix_secs - saved.saved_at_unix_secs <= max_age_secs;

            saved.schema_version == 1
                && saved.benchmark_profile_id == benchmark_profile_id
                && saved.filter_class == filter_class
                && saved.catalog_revision == current_catalog_revision
                && age_is_valid
        })
        .unwrap_or(false);

    let mut desired_ids = HashSet::<String>::new();

    if shortlist_is_usable {
        if let Some(saved) = shortlist {
            desired_ids.extend(saved.endpoint_ids.iter().cloned());
        }
    }

    desired_ids.extend(pinned_endpoint_ids.iter().cloned());

    let mut found_ids = HashSet::new();
    let mut endpoints = Vec::new();

    for endpoint in catalog_endpoints {
        if endpoint.filter_class == filter_class && desired_ids.contains(&endpoint.endpoint_id) {
            found_ids.insert(endpoint.endpoint_id.clone());
            endpoints.push(endpoint.clone());
        }
    }

    let mut missing_endpoint_ids: Vec<String> =
        desired_ids.difference(&found_ids).cloned().collect();

    missing_endpoint_ids.sort();

    let full_scan_recommended = !shortlist_is_usable || endpoints.is_empty();

    QuickRetestPlan {
        endpoints,
        shortlist_was_usable: shortlist_is_usable,
        full_scan_recommended,
        missing_endpoint_ids,
    }
}

fn unix_time_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(
        endpoint_id: &str,
        filter_class: FilterClass,
        round: u8,
        elapsed_ms: f64,
        outcome: ProbeOutcome,
    ) -> EndpointReport {
        let config = BenchmarkConfig {
            min_attempts_for_shortlist: 1,
            ..BenchmarkConfig::default()
        };

        let samples = vec![ProbeSample {
            round,
            hostname: "example.com".into(),
            query_type: QueryType::A,
            elapsed_ms,
            transport_used: Some(TransportUsed::Udp),
            outcome,
        }];

        EndpointReport {
            benchmark_profile_id: "global".into(),
            endpoint_id: endpoint_id.into(),
            profile_id: "test".into(),
            provider: "test".into(),
            variant: "test".into(),
            region_label: "test".into(),
            address: "192.0.2.1".into(),
            port: 53,
            filter_class,
            evidence_status: EvidenceStatus::UserProvided,
            privacy_status: PrivacyStatus::Unknown,
            source_reference_for_review: None,
            note: String::new(),
            measured_at_unix_secs: 1,
            stats: calculate_stats(&samples, config),
            samples,
        }
    }

    #[test]
    fn query_has_expected_transaction_id_and_question() {
        let target = ProbeTarget::generic("Example.COM").unwrap();
        let packet = build_dns_query(0x1234, &target.hostname, QueryType::A).unwrap();

        assert_eq!(&packet[0..2], &[0x12, 0x34]);
        assert_eq!(read_u16(&packet, 4).unwrap(), 1);
        assert_eq!(read_u16(&packet, packet.len() - 4).unwrap(), 1);
    }

    #[test]
    fn parses_a_matching_a_answer() {
        let target = ProbeTarget::generic("example.com").unwrap();
        let id = 0x4321;
        let mut response = build_dns_query(id, &target.hostname, QueryType::A).unwrap();

        response[2..4].copy_from_slice(&0x8180u16.to_be_bytes()); // QR, RD, RA, NOERROR
        response[6..8].copy_from_slice(&1u16.to_be_bytes()); // ANCOUNT=1

        // Compressed owner name -> QNAME at offset 12.
        response.extend_from_slice(&[0xc0, 0x0c]);
        response.extend_from_slice(&1u16.to_be_bytes()); // TYPE=A
        response.extend_from_slice(&1u16.to_be_bytes()); // CLASS=IN
        response.extend_from_slice(&60u32.to_be_bytes()); // TTL
        response.extend_from_slice(&4u16.to_be_bytes()); // RDLENGTH
        response.extend_from_slice(&[93, 184, 216, 34]); // 93.184.216.34

        let parsed = parse_dns_response(&response, id, &target.hostname, QueryType::A).unwrap();

        assert!(!parsed.truncated);
        assert_eq!(parsed.rcode, 0);
        assert_eq!(parsed.answer_count, 1);
        assert_eq!(parsed.matching_answer_count, 1);
    }

    #[test]
    fn rejects_wrong_transaction_id() {
        let target = ProbeTarget::generic("example.com").unwrap();
        let response = build_dns_query(7, &target.hostname, QueryType::A).unwrap();

        assert!(parse_dns_response(&response, 8, &target.hostname, QueryType::A).is_err());
    }

    #[test]
    fn rejects_question_name_mismatch() {
        let response = build_dns_query(9, "example.net", QueryType::A).unwrap();
        let mut response = response;
        response[2..4].copy_from_slice(&0x8180u16.to_be_bytes());

        assert!(parse_dns_response(&response, 9, "example.com", QueryType::A).is_err());
    }

    #[test]
    fn does_not_include_iran_candidates_in_default_selection() {
        let endpoints = select_catalog_endpoints(CatalogSelection::default()).unwrap();

        assert!(endpoints.iter().any(|e| e.provider == "Cloudflare"));
        assert!(!endpoints.iter().any(|e| e.provider == "Shecan"));
        assert!(!endpoints.iter().any(|e| e.provider == "Electro"));
    }

    #[test]
    fn additional_candidates_require_explicit_selection() {
        let endpoints = select_catalog_endpoints(CatalogSelection {
            include_global_seed_list: true,
            include_additional_candidates: true,
            include_network_local_candidates: false,
        })
        .unwrap();

        assert!(endpoints.iter().any(|e| e.provider == "Shecan"));
    }

    #[test]
    fn r6_profile_refuses_to_invent_hostnames() {
        assert!(r6_europe_profile(&[]).is_err());
    }

    #[test]
    fn r6_profile_requires_official_ubisoft_source() {
        let host = VerifiedR6Host {
            hostname: "example.com".into(),
            official_source_url: "https://random.example.org/r6".into(),
            reviewed_at_utc: "2026-12-27T12:00:00Z".into(),
        };

        assert!(r6_europe_profile(&[host]).is_err());
    }

    #[test]
    fn quick_retest_never_uses_stale_latency_as_live_data() {
        let saved = CandidateShortlist {
            schema_version: 1,
            benchmark_profile_id: "global".into(),
            filter_class: FilterClass::Standard,
            catalog_revision: "old-catalog".into(),
            saved_at_unix_secs: 10,
            endpoint_ids: vec!["old-endpoint".into()],
        };

        let plan = select_quick_retest(
            &[],
            Some(&saved),
            "global",
            FilterClass::Standard,
            &[],
            DNS_CATALOG_REVISION,
            20,
            SHORTLIST_MAX_AGE_SECS,
        );

        assert!(!plan.shortlist_was_usable);
        assert!(plan.full_scan_recommended);
        assert!(plan.endpoints.is_empty());
    }
}
