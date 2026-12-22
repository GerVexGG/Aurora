use super::{Output, Row, error, invalid};
use crate::aurora_core::contracts::{Category, Error};
use hickory_proto::{
    op::{Message, MessageType, Query, ResponseCode},
    rr::{Name, RecordType as Rr},
};
use serde::Deserialize;
use std::net::{IpAddr, SocketAddr};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpStream, UdpSocket},
};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub(crate) enum RecordType {
    A,
    Aaaa,
    Cname,
    Mx,
    Txt,
    Ns,
    Soa,
    Ptr,
    Srv,
    Caa,
}

impl From<RecordType> for Rr {
    fn from(value: RecordType) -> Self {
        match value {
            RecordType::A => Self::A,
            RecordType::Aaaa => Self::AAAA,
            RecordType::Cname => Self::CNAME,
            RecordType::Mx => Self::MX,
            RecordType::Txt => Self::TXT,
            RecordType::Ns => Self::NS,
            RecordType::Soa => Self::SOA,
            RecordType::Ptr => Self::PTR,
            RecordType::Srv => Self::SRV,
            RecordType::Caa => Self::CAA,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Resolver {
    System,
    Custom { address: String },
    Cloudflare,
    Google,
    Quad9,
}

impl Resolver {
    pub(super) fn endpoint(&self) -> Result<(&'static str, Option<IpAddr>), Error> {
        Ok(match self {
            Self::System => ("Системный DNS Windows", None),
            Self::Cloudflare => ("Cloudflare", Some("1.1.1.1".parse().unwrap())),
            Self::Google => ("Google Public DNS", Some("8.8.8.8".parse().unwrap())),
            Self::Quad9 => ("Quad9", Some("9.9.9.9".parse().unwrap())),
            Self::Custom { address } => (
                "Пользовательский",
                Some(
                    address
                        .trim()
                        .parse::<IpAddr>()
                        .ok()
                        .filter(|ip| !ip.is_unspecified() && !ip.is_multicast())
                        .ok_or_else(|| invalid("Укажите IPv4 или IPv6 DNS-сервера."))?,
                ),
            ),
        })
    }
}
pub(super) struct MeasuredDns {
    pub code: String,
    pub transport: &'static str,
    pub has_record: bool,
}

pub(super) async fn measure(
    input: &str,
    rr: RecordType,
    resolver: &Resolver,
) -> Result<MeasuredDns, Error> {
    let question = question(input, Rr::from(rr))?;
    let (_, server) = resolver.endpoint()?;
    let (reply, transport) = if let Some(ip) = server {
        direct(SocketAddr::new(ip, 53), question.clone()).await?
    } else {
        system::lookup(&question).await?
    };
    validate_response(&question, &reply)?;
    Ok(MeasuredDns {
        code: response_code(reply.metadata.response_code),
        transport,
        has_record: reply
            .answers
            .iter()
            .any(|record| record.record_type() == question.query_type()),
    })
}

fn local_error(cause: std::io::Error) -> Error {
    let mut failure = error(
        "dns_connection",
        Category::DependencyUnavailable,
        "Не удалось связаться с DNS-резолвером.",
    );
    failure.os_code = cause.raw_os_error();
    failure
}

fn malformed() -> Error {
    error(
        "dns_malformed",
        Category::PartialFailure,
        "DNS вернул несогласованный или повреждённый ответ.",
    )
}

fn question(input: &str, rr: Rr) -> Result<Query, Error> {
    let input = input.trim();
    if input.is_empty()
        || input.len() > 512
        || input.chars().any(|c| c.is_whitespace() || c.is_control())
        || input.contains(['/', '\\', '@', ':', '%', '*'])
            && !(rr == Rr::PTR && input.parse::<IpAddr>().is_ok())
    {
        return Err(invalid("Укажите доменное имя или IP для запроса PTR."));
    }
    let name = if rr == Rr::PTR
        && let Ok(ip) = input.parse::<IpAddr>()
    {
        Name::from(ip)
    } else {
        if input.parse::<IpAddr>().is_ok() || !input.contains('.') {
            return Err(invalid("Укажите полное доменное имя. Для IP выберите PTR."));
        }
        let mut name = Name::from_utf8(input).map_err(|_| invalid("Некорректное DNS-имя."))?;
        name.set_fqdn(true);
        name
    };
    Ok(Query::query(name, rr))
}

pub(super) async fn lookup(
    input: &str,
    rr: RecordType,
    resolver: Resolver,
) -> Result<Output, Error> {
    let rr = Rr::from(rr);
    let question = question(input, rr)?;
    let (provider, server) = resolver.endpoint()?;
    let (response, transport) = if let Some(server) = server {
        direct(SocketAddr::new(server, 53), question.clone()).await?
    } else {
        system::lookup(&question).await?
    };
    response_rows(question, response, provider, server, transport)
}

fn validate_response(question: &Query, response: &Message) -> Result<(), Error> {
    if response.metadata.message_type != MessageType::Response
        || response.metadata.truncation
        || (!response.queries.is_empty()
            && response.queries.as_slice() != std::slice::from_ref(question))
    {
        return Err(malformed());
    }
    Ok(())
}

fn response_code(code: ResponseCode) -> String {
    match code {
        ResponseCode::NoError => "NOERROR".into(),
        ResponseCode::NXDomain => "NXDOMAIN".into(),
        ResponseCode::ServFail => "SERVFAIL".into(),
        ResponseCode::Refused => "REFUSED".into(),
        ResponseCode::FormErr => "FORMERR".into(),
        ResponseCode::NotImp => "NOTIMP".into(),
        other => format!("RCODE {}", u16::from(other)),
    }
}

fn response_rows(
    question: Query,
    response: Message,
    provider: &str,
    server: Option<IpAddr>,
    transport: &str,
) -> Result<Output, Error> {
    validate_response(&question, &response)?;
    let mut output = Output::default();
    let section = "DNS Lookup";
    output.row(section, "Имя запроса", question.name().to_ascii());
    output.row(section, "Тип запроса", question.query_type());
    output.row(section, "Резолвер", provider);
    if let Some(server) = server {
        output.row(section, "DNS-сервер", server);
    }
    output.row(section, "Транспорт", transport);
    let code = response.metadata.response_code;
    let has_record = response
        .answers
        .iter()
        .any(|record| record.record_type() == question.query_type());
    output.row(section, "Код ответа", response_code(code));
    if code != ResponseCode::NoError {
        output
            .warnings
            .push("DNS вернул отрицательный ответ.".into());
    } else if !has_record {
        output.row(
            section,
            "Результат",
            "NOERROR · запрошенный тип записи отсутствует",
        );
    }
    for record in response.answers.iter().take(128) {
        let value: String = record.data.to_string().chars().take(2048).collect();
        output.rows.push(Row {
            section: "Записи ответа".into(),
            field: format!("{} · {}", record.name.to_ascii(), record.record_type()),
            value,
            ttl: Some(record.ttl),
        });
    }
    if response.answers.len() > 128 {
        output.row(section, "Предел", "Показаны первые 128 записей ответа.");
    }
    Ok(output)
}

async fn direct(server: SocketAddr, question: Query) -> Result<(Message, &'static str), Error> {
    let mut query = Message::query();
    query.metadata.recursion_desired = true;
    query.add_query(question.clone());
    let request = query.to_vec().map_err(|_| malformed())?;
    let bind = if server.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    };
    let socket = UdpSocket::bind(bind).await.map_err(local_error)?;
    socket.connect(server).await.map_err(local_error)?;
    socket.send(&request).await.map_err(local_error)?;
    let mut bytes = vec![0u8; 65535];
    loop {
        let n = socket.recv(&mut bytes).await.map_err(local_error)?;
        if n < 12 || bytes[..2] != request[..2] || bytes[2] & 0x80 == 0 {
            continue;
        }
        // A truncated payload may end in the middle of an RR. Inspect the header before parsing.
        if bytes[2] & 0x02 != 0 {
            let mut tcp = TcpStream::connect(server).await.map_err(local_error)?;
            let mut frame = Vec::with_capacity(request.len() + 2);
            frame.extend_from_slice(&(request.len() as u16).to_be_bytes());
            frame.extend_from_slice(&request);
            tcp.write_all(&frame).await.map_err(local_error)?;
            let length = usize::from(tcp.read_u16().await.map_err(local_error)?);
            tcp.read_exact(&mut bytes[..length])
                .await
                .map_err(local_error)?;
            let response = Message::from_vec(&bytes[..length]).map_err(|_| malformed())?;
            if response.metadata.id != query.metadata.id
                || response.queries.as_slice() != std::slice::from_ref(&question)
            {
                return Err(malformed());
            }
            return Ok((response, "TCP после усечённого UDP"));
        }
        let response = Message::from_vec(&bytes[..n]).map_err(|_| malformed())?;
        if response.queries.as_slice() != std::slice::from_ref(&question) {
            continue;
        }
        return Ok((response, "UDP"));
    }
}

#[cfg(windows)]
mod system {
    use super::*;
    use std::{ffi::c_void, sync::OnceLock};
    use tokio::sync::oneshot;
    use windows::{
        Win32::{
            NetworkManagement::Dns::{
                DNS_QUERY_RAW_CANCEL, DNS_QUERY_RAW_REQUEST, DNS_QUERY_RAW_RESULT,
            },
            System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        },
        core::{PWSTR, s, w},
    };

    type EntryPoint = unsafe extern "system" fn() -> isize;
    type Start =
        unsafe extern "system" fn(*const DNS_QUERY_RAW_REQUEST, *mut DNS_QUERY_RAW_CANCEL) -> i32;
    type Cancel = unsafe extern "system" fn(*const DNS_QUERY_RAW_CANCEL) -> i32;
    type Free = unsafe extern "system" fn(*const DNS_QUERY_RAW_RESULT);
    type Raw = (i32, Vec<u8>, u32);
    struct Api {
        start: Start,
        cancel: Cancel,
        free: Free,
    }
    fn api() -> Option<&'static Api> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        API.get_or_init(|| unsafe {
            let library =
                LoadLibraryExW(w!("dnsapi.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            Some(Api {
                start: std::mem::transmute::<EntryPoint, Start>(GetProcAddress(
                    library,
                    s!("DnsQueryRaw"),
                )?),
                cancel: std::mem::transmute::<EntryPoint, Cancel>(GetProcAddress(
                    library,
                    s!("DnsCancelQueryRaw"),
                )?),
                free: std::mem::transmute::<EntryPoint, Free>(GetProcAddress(
                    library,
                    s!("DnsQueryRawResultFree"),
                )?),
            })
        })
        .as_ref()
    }

    unsafe extern "system" fn complete(
        context: *const c_void,
        result: *const DNS_QUERY_RAW_RESULT,
    ) {
        // DnsQueryRaw hands over the context exactly once when it returns DNS_REQUEST_PENDING.
        let sender = unsafe { Box::from_raw(context.cast_mut().cast::<oneshot::Sender<Raw>>()) };
        let raw = if let Some(result) = unsafe { result.as_ref() } {
            let size = result.queryRawResponseSize as usize;
            let packet = if (12..=65_537).contains(&size) && !result.queryRawResponse.is_null() {
                unsafe { std::slice::from_raw_parts(result.queryRawResponse, size) }.to_vec()
            } else {
                Vec::new()
            };
            (result.queryStatus, packet, result.protocol)
        } else {
            (-1, Vec::new(), 0)
        };
        if !result.is_null()
            && let Some(api) = api()
        {
            unsafe { (api.free)(result) };
        }
        let _ = sender.send(raw);
    }

    struct Pending {
        token: DNS_QUERY_RAW_CANCEL,
        api: &'static Api,
        active: bool,
    }
    impl Drop for Pending {
        fn drop(&mut self) {
            if self.active {
                unsafe { (self.api.cancel)(&self.token) };
            }
        }
    }

    pub(super) async fn lookup(question: &Query) -> Result<(Message, &'static str), Error> {
        let api = api().ok_or_else(|| {
            error(
                "dns_system_unsupported",
                Category::Unsupported,
                "Windows не предоставляет DNS Raw API. Выберите прямой резолвер.",
            )
        })?;
        let (receiver, mut pending) = start(question, api)?;
        let (status, bytes, protocol) = receiver.await.map_err(|_| malformed())?;
        pending.active = false;
        if !bytes.is_empty() {
            // Windows supplies a TCP frame when protocol=TCP, even for an underlying UDP or DoH query.
            let wire = if bytes.len() >= 14
                && u16::from_be_bytes([bytes[0], bytes[1]]) as usize == bytes.len() - 2
            {
                &bytes[2..]
            } else {
                bytes.as_slice()
            };
            return Ok((
                Message::from_vec(wire).map_err(|_| malformed())?,
                match protocol {
                    1 => "Windows DNS Client · UDP",
                    2 => "Windows DNS Client · TCP",
                    3 => "Windows DNS Client · DoH",
                    4 => "Windows DNS Client · DoT",
                    5 => "Windows DNS Client · кеш / локально",
                    _ => "Windows DNS Client",
                },
            ));
        }
        let code = match status {
            0 | 9501 => ResponseCode::NoError,
            9002 => ResponseCode::ServFail,
            9003 => ResponseCode::NXDomain,
            9005 => ResponseCode::Refused,
            1460 | 10060 => {
                return Err(error(
                    "dns_timeout",
                    Category::Timeout,
                    "DNS-резолвер не ответил вовремя.",
                ));
            }
            _ => {
                return Err(error(
                    "dns_system_failed",
                    Category::DependencyUnavailable,
                    "Windows не смогла завершить DNS-запрос.",
                ));
            }
        };
        Ok((
            Message::error_msg(0, hickory_proto::op::OpCode::Query, code),
            "Windows DNS Client",
        ))
    }

    fn start(
        question: &Query,
        api: &'static Api,
    ) -> Result<(oneshot::Receiver<Raw>, Pending), Error> {
        let mut name: Vec<u16> = question
            .name()
            .to_ascii()
            .encode_utf16()
            .chain([0])
            .collect();
        let (sender, receiver) = oneshot::channel::<Raw>();
        let context = Box::into_raw(Box::new(sender)).cast();
        let request = DNS_QUERY_RAW_REQUEST {
            version: 1,
            resultsVersion: 1,
            dnsQueryName: PWSTR(name.as_mut_ptr()),
            dnsQueryType: u16::from(question.query_type()),
            queryOptions: 0x0010_0000,
            queryCompletionCallback: Some(complete),
            queryContext: context,
            protocol: 2,
            ..Default::default()
        };
        let mut token = DNS_QUERY_RAW_CANCEL::default();
        let status = unsafe { (api.start)(&request, &mut token) };
        if status != 9506 {
            drop(unsafe { Box::from_raw(context.cast::<oneshot::Sender<Raw>>()) });
            return Err(error(
                "dns_system_failed",
                Category::DependencyUnavailable,
                "Не удалось начать DNS-запрос через Windows.",
            ));
        }
        Ok((
            receiver,
            Pending {
                token,
                api,
                active: true,
            },
        ))
    }
}

#[cfg(not(windows))]
mod system {
    use super::*;
    pub(super) async fn lookup(_: &Query) -> Result<(Message, &'static str), Error> {
        Err(error(
            "dns_system_unsupported",
            Category::Unsupported,
            "Системный резолвер доступен в Windows.",
        ))
    }
}

#[test]
fn dns_names_are_absolute_and_ptr_reverses_ipv6() {
    assert!(
        question("пример.рф", Rr::A)
            .unwrap()
            .name()
            .to_ascii()
            .contains("xn--")
    );
    assert!(
        question("2001:db8::1", Rr::PTR)
            .unwrap()
            .name()
            .to_ascii()
            .ends_with(".ip6.arpa.")
    );
    assert!(question("https://example.com", Rr::A).is_err());
}
