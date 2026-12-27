//! Read-only network monitoring.
//!
//! Windows adapter counters and socket tables are read through IP Helper.
//! Received/sent byte rates are per-interface counter deltas; they are not
//! Internet speed tests. Adapter "Up" does not prove Internet connectivity.
//! DNS, routes, and adapter settings are never modified.

use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    time::{Duration, Instant, SystemTime},
};

#[derive(Clone, Debug, PartialEq)]
pub enum Measurement<T> {
    Available(T),
    Partial { value: T, reason: String },
    Unsupported(String),
    Unavailable(String),
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterOperationalStatus {
    Up,
    Down,
    Testing,
    Unknown,
    Dormant,
    NotPresent,
    LowerLayerDown,
    Other(u32),
}

impl AdapterOperationalStatus {
    fn from_windows_ip_helper(value: u32) -> Self {
        match value {
            1 => Self::Up,
            2 => Self::Down,
            3 => Self::Testing,
            4 => Self::Unknown,
            5 => Self::Dormant,
            6 => Self::NotPresent,
            7 => Self::LowerLayerDown,
            other => Self::Other(other),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawAdapter {
    pub interface_index: u32,
    pub name: String,
    pub description: String,
    pub operational_status: AdapterOperationalStatus,
    pub received_octets: u64,
    pub sent_octets: u64,
    pub receive_link_bits_per_sec: Option<u64>,
    pub transmit_link_bits_per_sec: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NetworkAdapter {
    pub interface_index: u32,
    pub name: String,
    pub description: String,
    pub operational_status: AdapterOperationalStatus,
    pub received_octets_total: u64,
    pub sent_octets_total: u64,
    /// Received interface bytes per second, measured from successive counters.
    pub received_bytes_per_sec: Measurement<f64>,
    /// Sent interface bytes per second, measured from successive counters.
    pub sent_bytes_per_sec: Measurement<f64>,
    pub receive_link_bits_per_sec: Option<u64>,
    pub transmit_link_bits_per_sec: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionProtocol {
    Tcp,
    Udp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TcpState {
    Closed,
    Listen,
    SynSent,
    SynReceived,
    Established,
    FinWait1,
    FinWait2,
    CloseWait,
    Closing,
    LastAck,
    TimeWait,
    DeleteTcb,
    Other(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkConnection {
    pub protocol: ConnectionProtocol,
    pub local_address: IpAddr,
    pub local_port: u16,
    /// UDP endpoint rows do not have a remote peer in the IP Helper table.
    pub remote_address: Option<IpAddr>,
    pub remote_port: Option<u16>,
    pub local_scope_id: Option<u32>,
    pub remote_scope_id: Option<u32>,
    pub tcp_state: Option<TcpState>,
    pub process_id: u32,
}

/// Placeholder type for a future measured per-process counter source.
/// No such byte counters are fabricated by this module.
#[derive(Clone, Debug, PartialEq)]
pub struct ProcessNetworkUsage {
    pub process_id: u32,
    pub received_bytes_per_sec: f64,
    pub sent_bytes_per_sec: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NetworkSnapshot {
    pub sampled_at: SystemTime,
    pub adapters: Measurement<Vec<NetworkAdapter>>,
    /// TCP connections plus UDP local endpoints. UDP rows have no inferred peer.
    pub active_connections: Measurement<Vec<NetworkConnection>>,
    pub latency_ms: Measurement<f64>,
    pub packet_loss_percent: Measurement<f64>,
    pub per_process_usage: Measurement<Vec<ProcessNetworkUsage>>,
    pub internet_reachable: Measurement<bool>,
}

pub trait NetworkSource {
    fn read_adapters(&mut self) -> Measurement<Vec<RawAdapter>>;
    fn read_tcp_connections(&mut self) -> Measurement<Vec<NetworkConnection>>;
    fn read_udp_endpoints(&mut self) -> Measurement<Vec<NetworkConnection>>;
}

#[derive(Default)]
pub struct PlatformSource;

#[derive(Clone, Copy)]
struct CounterBaseline {
    at: Instant,
    received_octets: u64,
    sent_octets: u64,
}

pub struct NetworkMonitor<S: NetworkSource = PlatformSource> {
    source: S,
    previous: HashMap<u32, CounterBaseline>,
}

impl NetworkMonitor<PlatformSource> {
    pub fn new() -> Self {
        Self::with_source(PlatformSource)
    }
}

impl Default for NetworkMonitor<PlatformSource> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: NetworkSource> NetworkMonitor<S> {
    pub fn with_source(source: S) -> Self {
        Self {
            source,
            previous: HashMap::new(),
        }
    }

    pub fn sample(&mut self) -> NetworkSnapshot {
        self.sample_at(SystemTime::now(), Instant::now())
    }

    /// `sample_at` makes counter-rate behavior deterministic in tests.
    pub fn sample_at(
        &mut self,
        sampled_at: SystemTime,
        monotonic_at: Instant,
    ) -> NetworkSnapshot {
        let adapters = self.sample_adapters(self.source.read_adapters(), monotonic_at);
        let tcp = self.source.read_tcp_connections();
        let udp = self.source.read_udp_endpoints();

        NetworkSnapshot {
            sampled_at,
            adapters,
            active_connections: combine_measurements(tcp, udp),
            latency_ms: Measurement::Unsupported(
                "No explicit latency probe is configured; adapter counters do not measure latency."
                    .into(),
            ),
            packet_loss_percent: Measurement::Unsupported(
                "End-to-end packet loss requires an active probe; interface counters are not packet-loss measurements."
                    .into(),
            ),
            per_process_usage: Measurement::Unsupported(
                "The socket tables identify process IDs but do not provide per-process byte counters."
                    .into(),
            ),
            internet_reachable: Measurement::Unsupported(
                "An operational adapter is not proof of Internet reachability; no reachability probe is configured."
                    .into(),
            ),
        }
    }

    fn sample_adapters(
        &mut self,
        source: Measurement<Vec<RawAdapter>>,
        at: Instant,
    ) -> Measurement<Vec<NetworkAdapter>> {
        match source {
            Measurement::Available(rows) => {
                Measurement::Available(self.make_adapter_samples(rows, at))
            }
            Measurement::Partial { value, reason } => Measurement::Partial {
                value: self.make_adapter_samples(value, at),
                reason,
            },
            Measurement::Unsupported(reason) => {
                self.previous.clear();
                Measurement::Unsupported(reason)
            }
            Measurement::Unavailable(reason) => {
                self.previous.clear();
                Measurement::Unavailable(reason)
            }
            Measurement::Error(reason) => {
                self.previous.clear();
                Measurement::Error(reason)
            }
        }
    }

    fn make_adapter_samples(
        &mut self,
        rows: Vec<RawAdapter>,
        at: Instant,
    ) -> Vec<NetworkAdapter> {
        let mut seen = HashSet::new();
        let mut result = Vec::with_capacity(rows.len());

        for row in rows {
            seen.insert(row.interface_index);
            let old = self.previous.get(&row.interface_index).copied();

            let received_rate = counter_rate(
                row.received_octets,
                old.map(|baseline| (baseline.received_octets, baseline.at)),
                at,
            );
            let sent_rate = counter_rate(
                row.sent_octets,
                old.map(|baseline| (baseline.sent_octets, baseline.at)),
                at,
            );

            self.previous.insert(
                row.interface_index,
                CounterBaseline {
                    at,
                    received_octets: row.received_octets,
                    sent_octets: row.sent_octets,
                },
            );

            result.push(NetworkAdapter {
                interface_index: row.interface_index,
                name: row.name,
                description: row.description,
                operational_status: row.operational_status,
                received_octets_total: row.received_octets,
                sent_octets_total: row.sent_octets,
                received_bytes_per_sec: received_rate,
                sent_bytes_per_sec: sent_rate,
                receive_link_bits_per_sec: row.receive_link_bits_per_sec,
                transmit_link_bits_per_sec: row.transmit_link_bits_per_sec,
            });
        }

        self.previous.retain(|index, _| seen.contains(index));
        result
    }
}

fn counter_rate(
    current: u64,
    previous: Option<(u64, Instant)>,
    at: Instant,
) -> Measurement<f64> {
    let Some((old_value, old_at)) = previous else {
        return Measurement::Unavailable("A second counter sample is required for a rate.".into());
    };

    let Some(delta) = current.checked_sub(old_value) else {
        return Measurement::Unavailable(
            "The interface counter decreased or reset; a new baseline was established.".into(),
        );
    };

    let Some(elapsed) = at.checked_duration_since(old_at) else {
        return Measurement::Unavailable("The monotonic sample time moved backwards.".into());
    };

    if elapsed.is_zero() {
        return Measurement::Unavailable(
            "The elapsed sample interval was zero; a rate cannot be calculated.".into(),
        );
    }

    let rate = delta as f64 / elapsed.as_secs_f64();
    if rate.is_finite() {
        Measurement::Available(rate)
    } else {
        Measurement::Error("The calculated interface rate was not finite.".into())
    }
}

fn combine_measurements<T>(
    first: Measurement<Vec<T>>,
    second: Measurement<Vec<T>>,
) -> Measurement<Vec<T>> {
    let mut values = Vec::new();
    let mut successful_sources = 0usize;
    let mut unsupported_sources = 0usize;
    let mut unavailable_sources = 0usize;
    let mut error_sources = 0usize;
    let mut reasons = Vec::new();

    for source in [first, second] {
        match source {
            Measurement::Available(items) => {
                successful_sources += 1;
                values.extend(items);
            }
            Measurement::Partial { value, reason } => {
                successful_sources += 1;
                values.extend(value);
                reasons.push(reason);
            }
            Measurement::Unsupported(reason) => {
                unsupported_sources += 1;
                reasons.push(reason);
            }
            Measurement::Unavailable(reason) => {
                unavailable_sources += 1;
                reasons.push(reason);
            }
            Measurement::Error(reason) => {
                error_sources += 1;
                reasons.push(reason);
            }
        }
    }

    if successful_sources == 2 && reasons.is_empty() {
        Measurement::Available(values)
    } else if successful_sources > 0 {
        Measurement::Partial {
            value: values,
            reason: reasons.join("; "),
        }
    } else if error_sources > 0 {
        Measurement::Error(reasons.join("; "))
    } else if unavailable_sources > 0 {
        Measurement::Unavailable(reasons.join("; "))
    } else if unsupported_sources > 0 {
        Measurement::Unsupported(reasons.join("; "))
    } else {
        Measurement::Unavailable("No connection-source result was available.".into())
    }
}

impl NetworkSource for PlatformSource {
    fn read_adapters(&mut self) -> Measurement<Vec<RawAdapter>> {
        #[cfg(windows)]
        {
            windows_impl::read_adapters()
                .map(Measurement::Available)
                .unwrap_or_else(Measurement::Error)
        }
        #[cfg(not(windows))]
        {
            Measurement::Unsupported(
                "Adapter enumeration in this module is implemented with Windows IP Helper."
                    .into(),
            )
        }
    }

    fn read_tcp_connections(&mut self) -> Measurement<Vec<NetworkConnection>> {
        #[cfg(windows)]
        {
            windows_impl::read_tcp_connections()
        }
        #[cfg(not(windows))]
        {
            Measurement::Unsupported(
                "TCP connection enumeration in this module is implemented with Windows IP Helper."
                    .into(),
            )
        }
    }

    fn read_udp_endpoints(&mut self) -> Measurement<Vec<NetworkConnection>> {
        #[cfg(windows)]
        {
            windows_impl::read_udp_endpoints()
        }
        #[cfg(not(windows))]
        {
            Measurement::Unsupported(
                "UDP endpoint enumeration in this module is implemented with Windows IP Helper."
                    .into(),
            )
        }
    }
}

#[cfg(windows)]
#[allow(non_snake_case)]
mod windows_impl {
    use super::*;
    use std::{ffi::c_void, mem::size_of, ptr, slice};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        FreeMibTable, GetIfTable2, MIB_IF_TABLE2,
    };

    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 23;
    const TCP_TABLE_OWNER_PID_ALL: i32 = 5;
    const UDP_TABLE_OWNER_PID: i32 = 1;

    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn GetExtendedTcpTable(
            table: *mut c_void,
            size: *mut u32,
            order: i32,
            address_family: u32,
            table_class: i32,
            reserved: u32,
        ) -> u32;

        fn GetExtendedUdpTable(
            table: *mut c_void,
            size: *mut u32,
            order: i32,
            address_family: u32,
            table_class: i32,
            reserved: u32,
        ) -> u32;
    }

    struct MibTableGuard(*mut MIB_IF_TABLE2);

    impl Drop for MibTableGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    FreeMibTable(self.0 as *const c_void);
                }
            }
        }
    }

    fn read_adapters() -> Result<Vec<RawAdapter>, String> {
        let mut table: *mut MIB_IF_TABLE2 = ptr::null_mut();
        let code = unsafe { GetIfTable2(&mut table) };
        if code != 0 {
            return Err(format!("GetIfTable2 failed with Windows error {code}."));
        }
        if table.is_null() {
            return Err("GetIfTable2 returned a null table.".into());
        }

        let _guard = MibTableGuard(table);
        let table_ref = unsafe { &*table };
        let count = table_ref.NumEntries as usize;

        if count == 0 {
            return Ok(Vec::new());
        }

        let rows = unsafe { slice::from_raw_parts(table_ref.Table.as_ptr(), count) };
        Ok(rows
            .iter()
            .map(|row| RawAdapter {
                interface_index: row.InterfaceIndex,
                name: wide_string(&row.Alias),
                description: wide_string(&row.Description),
                operational_status: AdapterOperationalStatus::from_windows_ip_helper(
                    row.OperStatus as u32,
                ),
                received_octets: row.InOctets,
                sent_octets: row.OutOctets,
                receive_link_bits_per_sec: nonzero(row.ReceiveLinkSpeed),
                transmit_link_bits_per_sec: nonzero(row.TransmitLinkSpeed),
            })
            .collect())
    }

    fn wide_string(value: &[u16]) -> String {
        let end = value.iter().position(|unit| *unit == 0).unwrap_or(value.len());
        String::from_utf16_lossy(&value[..end]).trim().to_owned()
    }

    fn nonzero(value: u64) -> Option<u64> {
        (value != 0).then_some(value)
    }

    type TableQuery =
        unsafe extern "system" fn(*mut c_void, *mut u32, i32, u32, i32, u32) -> u32;

    fn query_raw_table(
        query: TableQuery,
        address_family: u32,
        table_class: i32,
    ) -> Result<Vec<u8>, String> {
        let mut size = 0u32;
        let first_code = unsafe {
            query(
                ptr::null_mut(),
                &mut size,
                0,
                address_family,
                table_class,
                0,
            )
        };

        if first_code == 0 && size == 0 {
            return Ok(Vec::new());
        }
        if first_code != 0 && first_code != ERROR_INSUFFICIENT_BUFFER {
            return Err(format!(
                "Windows IP Helper table query failed with error {first_code}."
            ));
        }
        if size == 0 {
            return Err("Windows IP Helper returned an empty table size.".into());
        }

        for _ in 0..4 {
            let requested = size as usize;
            let word_count = requested
                .checked_add(size_of::<u64>() - 1)
                .ok_or_else(|| "Windows table allocation size overflow.".to_string())?
                / size_of::<u64>();

            let mut aligned = vec![0u64; word_count];
            let capacity = aligned
                .len()
                .checked_mul(size_of::<u64>())
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| "Windows table allocation exceeds the API size limit.".to_string())?;
            let mut returned_size = capacity;

            let code = unsafe {
                query(
                    aligned.as_mut_ptr().cast::<c_void>(),
                    &mut returned_size,
                    0,
                    address_family,
                    table_class,
                    0,
                )
            };

            if code == ERROR_INSUFFICIENT_BUFFER {
                if returned_size <= capacity {
                    return Err("Windows table grew but did not report a larger size.".into());
                }
                size = returned_size;
                continue;
            }
            if code != 0 {
                return Err(format!(
                    "Windows IP Helper table query failed with error {code}."
                ));
            }
            if returned_size > capacity {
                return Err("Windows IP Helper returned a size larger than the buffer.".into());
            }

            let bytes =
                unsafe { slice::from_raw_parts(aligned.as_ptr().cast::<u8>(), returned_size as usize) };
            return Ok(bytes.to_vec());
        }

        Err("Windows connection table changed repeatedly during enumeration.".into())
    }

    fn parse_rows<T: Copy>(bytes: &[u8]) -> Result<Vec<T>, String> {
        if bytes.len() < size_of::<u32>() {
            return Err("Windows IP Helper table is shorter than its row count.".into());
        }

        let count = u32::from_ne_bytes(bytes[0..4].try_into().unwrap()) as usize;
        let required = count
            .checked_mul(size_of::<T>())
            .and_then(|n| n.checked_add(size_of::<u32>()))
            .ok_or_else(|| "Windows IP Helper row-count overflow.".to_string())?;

        if required > bytes.len() {
            return Err("Windows IP Helper table has incomplete rows.".into());
        }

        let mut result = Vec::with_capacity(count);
        for index in 0..count {
            let offset = size_of::<u32>() + index * size_of::<T>();
            let row_ptr = unsafe { bytes.as_ptr().add(offset).cast::<T>() };
            result.push(unsafe { row_ptr.read_unaligned() });
        }
        Ok(result)
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct TcpRowV4 {
        state: u32,
        local_address: u32,
        local_port: u32,
        remote_address: u32,
        remote_port: u32,
        owning_pid: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct TcpRowV6 {
        local_address: [u8; 16],
        local_scope_id: u32,
        local_port: u32,
        remote_address: [u8; 16],
        remote_scope_id: u32,
        remote_port: u32,
        state: u32,
        owning_pid: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct UdpRowV4 {
        local_address: u32,
        local_port: u32,
        owning_pid: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct UdpRowV6 {
        local_address: [u8; 16],
        local_scope_id: u32,
        local_port: u32,
        owning_pid: u32,
    }

    fn host_port(network_order_port: u32) -> u16 {
        u16::from_be(network_order_port as u16)
    }

    fn tcp_state(value: u32) -> TcpState {
        match value {
            1 => TcpState::Closed,
            2 => TcpState::Listen,
            3 => TcpState::SynSent,
            4 => TcpState::SynReceived,
            5 => TcpState::Established,
            6 => TcpState::FinWait1,
            7 => TcpState::FinWait2,
            8 => TcpState::CloseWait,
            9 => TcpState::Closing,
            10 => TcpState::LastAck,
            11 => TcpState::TimeWait,
            12 => TcpState::DeleteTcb,
            other => TcpState::Other(other),
        }
    }

    fn combine_families<T>(
        ipv4: Result<Vec<T>, String>,
        ipv6: Result<Vec<T>, String>,
    ) -> Measurement<Vec<T>> {
        let first = ipv4
            .map(Measurement::Available)
            .unwrap_or_else(Measurement::Error);
        let second = ipv6
            .map(Measurement::Available)
            .unwrap_or_else(Measurement::Error);
        super::combine_measurements(first, second)
    }

    fn tcp_v4() -> Result<Vec<NetworkConnection>, String> {
        let bytes = query_raw_table(
            GetExtendedTcpTable,
            AF_INET,
            TCP_TABLE_OWNER_PID_ALL,
        )?;
        parse_rows::<TcpRowV4>(&bytes).map(|rows| {
            rows.into_iter()
                .map(|row| NetworkConnection {
                    protocol: ConnectionProtocol::Tcp,
                    local_address: IpAddr::V4(Ipv4Addr::from(row.local_address.to_ne_bytes())),
                    local_port: host_port(row.local_port),
                    remote_address: Some(IpAddr::V4(Ipv4Addr::from(
                        row.remote_address.to_ne_bytes(),
                    ))),
                    remote_port: Some(host_port(row.remote_port)),
                    local_scope_id: None,
                    remote_scope_id: None,
                    tcp_state: Some(tcp_state(row.state)),
                    process_id: row.owning_pid,
                })
                .collect()
        })
    }

    fn tcp_v6() -> Result<Vec<NetworkConnection>, String> {
        let bytes = query_raw_table(
            GetExtendedTcpTable,
            AF_INET6,
            TCP_TABLE_OWNER_PID_ALL,
        )?;
        parse_rows::<TcpRowV6>(&bytes).map(|rows| {
            rows.into_iter()
                .map(|row| NetworkConnection {
                    protocol: ConnectionProtocol::Tcp,
                    local_address: IpAddr::V6(Ipv6Addr::from(row.local_address)),
                    local_port: host_port(row.local_port),
                    remote_address: Some(IpAddr::V6(Ipv6Addr::from(row.remote_address))),
                    remote_port: Some(host_port(row.remote_port)),
                    local_scope_id: Some(row.local_scope_id),
                    remote_scope_id: Some(row.remote_scope_id),
                    tcp_state: Some(tcp_state(row.state)),
                    process_id: row.owning_pid,
                })
                .collect()
        })
    }

    fn udp_v4() -> Result<Vec<NetworkConnection>, String> {
        let bytes = query_raw_table(GetExtendedUdpTable, AF_INET, UDP_TABLE_OWNER_PID)?;
        parse_rows::<UdpRowV4>(&bytes).map(|rows| {
            rows.into_iter()
                .map(|row| NetworkConnection {
                    protocol: ConnectionProtocol::Udp,
                    local_address: IpAddr::V4(Ipv4Addr::from(row.local_address.to_ne_bytes())),
                    local_port: host_port(row.local_port),
                    remote_address: None,
                    remote_port: None,
                    local_scope_id: None,
                    remote_scope_id: None,
                    tcp_state: None,
                    process_id: row.owning_pid,
                })
                .collect()
        })
    }

    fn udp_v6() -> Result<Vec<NetworkConnection>, String> {
        let bytes = query_raw_table(GetExtendedUdpTable, AF_INET6, UDP_TABLE_OWNER_PID)?;
        parse_rows::<UdpRowV6>(&bytes).map(|rows| {
            rows.into_iter()
                .map(|row| NetworkConnection {
                    protocol: ConnectionProtocol::Udp,
                    local_address: IpAddr::V6(Ipv6Addr::from(row.local_address)),
                    local_port: host_port(row.local_port),
                    remote_address: None,
                    remote_port: None,
                    local_scope_id: Some(row.local_scope_id),
                    remote_scope_id: None,
                    tcp_state: None,
                    process_id: row.owning_pid,
                })
                .collect()
        })
    }

    fn read_tcp_connections() -> Measurement<Vec<NetworkConnection>> {
        combine_families(tcp_v4(), tcp_v6())
    }

    fn read_udp_endpoints() -> Measurement<Vec<NetworkConnection>> {
        combine_families(udp_v4(), udp_v6())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct MockSource {
        adapters: VecDeque<Measurement<Vec<RawAdapter>>>,
        tcp: VecDeque<Measurement<Vec<NetworkConnection>>>,
        udp: VecDeque<Measurement<Vec<NetworkConnection>>>,
    }

    fn pop_or_unsupported<T>(
        queue: &mut VecDeque<Measurement<Vec<T>>>,
    ) -> Measurement<Vec<T>> {
        queue.pop_front().unwrap_or_else(|| {
            Measurement::Unsupported("No mock source value was queued.".into())
        })
    }

    impl NetworkSource for MockSource {
        fn read_adapters(&mut self) -> Measurement<Vec<RawAdapter>> {
            pop_or_unsupported(&mut self.adapters)
        }

        fn read_tcp_connections(&mut self) -> Measurement<Vec<NetworkConnection>> {
            pop_or_unsupported(&mut self.tcp)
        }

        fn read_udp_endpoints(&mut self) -> Measurement<Vec<NetworkConnection>> {
            pop_or_unsupported(&mut self.udp)
        }
    }

    fn raw_adapter(received: u64, sent: u64) -> RawAdapter {
        RawAdapter {
            interface_index: 7,
            name: "Mock adapter".into(),
            description: "Test-only counter source".into(),
            operational_status: AdapterOperationalStatus::Up,
            received_octets: received,
            sent_octets: sent,
            receive_link_bits_per_sec: None,
            transmit_link_bits_per_sec: None,
        }
    }

    #[test]
    fn rates_require_two_samples_and_use_counter_deltas() {
        let source = MockSource {
            adapters: VecDeque::from([
                Measurement::Available(vec![raw_adapter(100, 50)]),
                Measurement::Available(vec![raw_adapter(300, 150)]),
            ]),
            tcp: VecDeque::from([
                Measurement::Available(vec![]),
                Measurement::Available(vec![]),
            ]),
            udp: VecDeque::from([
                Measurement::Available(vec![]),
                Measurement::Available(vec![]),
            ]),
        };
        let mut monitor = NetworkMonitor::with_source(source);
        let t0 = Instant::now();

        let first = monitor.sample_at(SystemTime::UNIX_EPOCH, t0);
        let Measurement::Available(first_adapters) = first.adapters else {
            panic!("mock adapters should be available");
        };
        assert!(matches!(
            first_adapters[0].received_bytes_per_sec,
            Measurement::Unavailable(_)
        ));

        let second = monitor.sample_at(
            SystemTime::UNIX_EPOCH + Duration::from_secs(2),
            t0 + Duration::from_secs(2),
        );
        let Measurement::Available(second_adapters) = second.adapters else {
            panic!("mock adapters should be available");
        };
        assert_eq!(
            second_adapters[0].received_bytes_per_sec,
            Measurement::Available(100.0)
        );
        assert_eq!(
            second_adapters[0].sent_bytes_per_sec,
            Measurement::Available(50.0)
        );
    }

    #[test]
    fn counter_reset_does_not_produce_a_negative_rate() {
        let source = MockSource {
            adapters: VecDeque::from([
                Measurement::Available(vec![raw_adapter(500, 500)]),
                Measurement::Available(vec![raw_adapter(10, 10)]),
            ]),
            tcp: VecDeque::new(),
            udp: VecDeque::new(),
        };
        let mut monitor = NetworkMonitor::with_source(source);
        let t0 = Instant::now();
        let _ = monitor.sample_at(SystemTime::UNIX_EPOCH, t0);
        let next = monitor.sample_at(
            SystemTime::UNIX_EPOCH + Duration::from_secs(1),
            t0 + Duration::from_secs(1),
        );
        let Measurement::Available(adapters) = next.adapters else {
            panic!("mock adapters should be available");
        };
        assert!(matches!(
            adapters[0].received_bytes_per_sec,
            Measurement::Unavailable(_)
        ));
    }

    #[test]
    fn unsupported_sources_are_not_replaced_with_fake_numbers() {
        let source = MockSource {
            adapters: VecDeque::from([Measurement::Unsupported("not exposed".into())]),
            tcp: VecDeque::from([Measurement::Unsupported("not exposed".into())]),
            udp: VecDeque::from([Measurement::Unsupported("not exposed".into())]),
        };
        let mut monitor = NetworkMonitor::with_source(source);
        let snapshot = monitor.sample();

        assert!(matches!(snapshot.adapters, Measurement::Unsupported(_)));
        assert!(matches!(
            snapshot.active_connections,
            Measurement::Unsupported(_)
        ));
        assert!(matches!(snapshot.latency_ms, Measurement::Unsupported(_)));
        assert!(matches!(
            snapshot.packet_loss_percent,
            Measurement::Unsupported(_)
        ));
        assert!(matches!(
            snapshot.per_process_usage,
            Measurement::Unsupported(_)
        ));
    }
}
