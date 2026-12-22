use super::{check, scm::Row};
use crate::aurora_core::{contracts::Error, operations::Ticket};
use quick_xml::{Reader, escape::unescape, events::Event};
use serde::Serialize;
use std::time::{Duration, Instant};
use windows::{
    Win32::System::EventLog::*,
    core::{PCWSTR, w},
};

struct Handle(EVT_HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { EvtClose(self.0) };
    }
}

#[derive(Clone, Serialize)]
pub(crate) struct Record {
    pub id: u32,
    pub level: u8,
    pub time: String,
    pub description: &'static str,
    pub correlation: &'static str,
    pub state: Option<String>,
}
#[derive(Clone, Serialize)]
pub(crate) struct Page {
    pub records: Vec<Record>,
    pub examined: usize,
    pub partial: bool,
}
fn description(id: u32) -> Option<&'static str> {
    Some(match id {
        7000..=7003 => "Ошибка запуска службы или её зависимости",
        7009 | 7011 => "Истекло время ожидания SCM",
        7022 => "Служба зависла при запуске",
        7023 | 7024 => "Служба завершилась с ошибкой",
        7031 | 7034 => "Неожиданное завершение службы",
        7035 => "SCM передал управляющую команду",
        7036 => "Изменилось состояние службы",
        7040 => "Изменился тип запуска",
        7045 => "Зарегистрирована служба",
        _ => return None,
    })
}
fn parse(xml: &str, row: &Row, level: Option<u8>) -> Option<Record> {
    let mut reader = Reader::from_str(xml);
    let (mut id, mut severity, mut time) = (None, None, None);
    let mut display = false;
    let mut name = false;
    let mut in_data = false;
    let mut state = None;
    loop {
        match reader.read_event().ok()? {
            Event::Start(e) if e.name().as_ref() == "EventID" => {
                id = reader.read_text(e.name()).ok()?.parse().ok()
            }
            Event::Start(e) if e.name().as_ref() == "Level" => {
                severity = reader.read_text(e.name()).ok()?.parse().ok()
            }
            Event::Start(e) if e.name().as_ref() == "EventData" => in_data = true,
            Event::End(e) if e.name().as_ref() == "EventData" => in_data = false,
            Event::Empty(e) if e.name().as_ref() == "TimeCreated" => {
                time = e
                    .attributes()
                    .flatten()
                    .find(|a| a.key.as_ref() == "SystemTime")
                    .and_then(|a| {
                        a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                            .ok()
                            .map(|v| v.into_owned())
                    });
            }
            Event::Start(e) if in_data && e.name().as_ref() == "Data" => {
                let key = e
                    .attributes()
                    .flatten()
                    .find(|a| a.key.as_ref() == "Name")
                    .and_then(|a| {
                        a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                            .ok()
                            .map(|v| v.into_owned())
                    });
                let content = reader.read_text(e.name()).ok()?;
                let value = unescape(&content).ok()?;
                match key.as_deref() {
                    Some("ServiceName") => name |= value.to_lowercase() == row.name.to_lowercase(),
                    Some("param4") if id == Some(7040) => {
                        name |= value.to_lowercase() == row.name.to_lowercase()
                    }
                    Some("param2") if id == Some(7036) => {
                        state = Some(value.chars().filter(|c| !c.is_control()).take(64).collect());
                    }
                    Some("param1") => {
                        name |= value.to_lowercase() == row.name.to_lowercase();
                        display |= value.to_lowercase() == row.display.to_lowercase();
                    }
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let (id, severity, time) = (id?, severity?, time?);
    if !name && !display || level.is_some_and(|v| v != severity) {
        return None;
    }
    Some(Record {
        id,
        level: severity,
        time,
        description: description(id)?,
        state,
        correlation: if name {
            "Системное имя в EventData"
        } else {
            "Точное отображаемое имя в EventData"
        },
    })
}
fn render(event: EVT_HANDLE) -> Option<String> {
    let (mut size, mut count) = (0, 0);
    let _ = unsafe {
        EvtRender(
            None,
            event,
            EvtRenderEventXml.0,
            0,
            None,
            &mut size,
            &mut count,
        )
    };
    if !(2..=128 * 1024).contains(&size) {
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    unsafe {
        EvtRender(
            None,
            event,
            EvtRenderEventXml.0,
            size,
            Some(buf.as_mut_ptr().cast()),
            &mut size,
            &mut count,
        )
    }
    .ok()?;
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}
pub(super) fn read(
    row: &Row,
    days: u32,
    level: Option<u8>,
    ticket: &Ticket,
) -> Result<Page, Error> {
    if !(1..=30).contains(&days) || level.is_some_and(|v| !(1..=4).contains(&v)) {
        return Err(super::invalid(
            "Период журнала от 1 до 30 дней, уровень от 1 до 4.",
        ));
    }
    let filter = format!(
        "*[System[Provider[@Name='Service Control Manager'] and TimeCreated[timediff(@SystemTime) <= {}]{}]]",
        u64::from(days) * 86400000,
        level.map(|n| format!(" and Level={n}")).unwrap_or_default()
    );
    let filter: Vec<_> = filter.encode_utf16().chain([0]).collect();
    let err = |e: windows::core::Error| {
        Error::io(
            "services",
            &std::io::Error::from_raw_os_error(e.code().0 & 0xffff),
        )
    };
    let q = Handle(
        unsafe {
            EvtQuery(
                None,
                w!("System"),
                PCWSTR(filter.as_ptr()),
                EvtQueryChannelPath.0 | EvtQueryReverseDirection.0,
            )
        }
        .map_err(err)?,
    );
    let start = Instant::now();
    let mut result = Page {
        records: vec![],
        examined: 0,
        partial: false,
    };
    while result.examined < 5000
        && result.records.len() < 200
        && start.elapsed() < Duration::from_secs(10)
    {
        check(ticket)?;
        let mut batch = [0isize; 24];
        let mut count = 0;
        if let Err(e) = unsafe { EvtNext(q.0, &mut batch, 250, 0, &mut count) } {
            match e.code().0 & 0xffff {
                259 => return Ok(result),
                1460 => {
                    result.partial = true;
                    return Ok(result);
                }
                _ if result.examined > 0 => {
                    result.partial = true;
                    return Ok(result);
                }
                _ => return Err(err(e)),
            }
        }
        let batch: Vec<_> = batch
            .into_iter()
            .take(count as usize)
            .map(|h| Handle(EVT_HANDLE(h)))
            .collect();
        if batch.is_empty() {
            break;
        }
        for event in batch {
            check(ticket)?;
            if result.records.len() >= 200 || result.examined >= 5000 {
                result.partial = true;
                return Ok(result);
            }
            result.examined += 1;
            if result.examined.is_multiple_of(96) {
                ticket.progress("Поиск событий SCM", None);
            }
            match render(event.0) {
                Some(xml) => {
                    if let Some(found) = parse(&xml, row, level) {
                        result.records.push(found);
                    }
                }
                None => result.partial = true,
            }
        }
    }
    result.partial = true;
    Ok(result)
}

#[test]
fn matches_only_structured_identity_and_honors_level() {
    let xml = r#"<Event><System><EventID>7040</EventID><Level>4</Level><TimeCreated SystemTime="2026-11-30T03:02:00Z"/></System><EventData><Data Name="param1">Имя &amp; тест</Data><Data Name="param4">Demo</Data></EventData></Event>"#;
    let state = windows::Win32::System::Services::SERVICE_STATUS_PROCESS::default();
    let row = Row::new("demo".into(), "Имя & тест".into(), &state);
    assert_eq!(parse(xml, &row, Some(4)).unwrap().id, 7040);
    assert!(parse(xml, &row, Some(2)).is_none());
    let other = Row::new("unrelated".into(), "тест".into(), &state);
    assert!(parse(xml, &other, None).is_none());
}
