use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(super) enum Status {
    Healthy,
    Warning,
    Critical,
    Unavailable,
    Inconclusive,
    NotTested,
}

#[derive(Default)]
pub(super) struct Evidence {
    pub interfaces: Option<usize>,
    pub routes: Option<(bool, bool)>,
    pub gateway: Option<(usize, usize, Option<f64>)>,
    pub dns: Option<(usize, usize)>,
    pub tcp: Option<(usize, usize)>,
    pub tls: Option<bool>,
    pub errors_delta: Option<u64>,
}

#[derive(Serialize)]
pub(super) struct Finding {
    pub title: &'static str,
    pub status: Status,
    pub confidence: &'static str,
    pub evidence: String,
    pub alternatives: &'static str,
    pub action: &'static str,
    pub limit: &'static str,
}

pub(super) fn overall(stages: impl IntoIterator<Item = Status>, findings: &[Finding]) -> Status {
    let tests: Vec<_> = stages
        .into_iter()
        .filter(|status| *status != Status::NotTested)
        .collect();
    if tests.is_empty() {
        return Status::NotTested;
    }
    let includes =
        |status| tests.contains(&status) || findings.iter().any(|finding| finding.status == status);
    if includes(Status::Critical) {
        Status::Critical
    } else if tests.iter().all(|status| *status == Status::Unavailable) {
        Status::Unavailable
    } else if includes(Status::Warning) || includes(Status::Unavailable) {
        Status::Warning
    } else if includes(Status::Inconclusive) {
        Status::Inconclusive
    } else {
        Status::Healthy
    }
}

pub(super) fn local_status(active: usize, routes: Option<(bool, bool)>) -> Status {
    match (active, routes) {
        (0, _) => Status::Critical,
        (_, Some((true, true))) => Status::Healthy,
        _ => Status::Inconclusive,
    }
}

pub(super) fn evaluate(data: &Evidence) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut emit = |title, status, confidence, evidence, alternatives, action, limit| {
        out.push(Finding {
            title,
            status,
            confidence,
            evidence,
            alternatives,
            action,
            limit,
        });
    };
    if data.interfaces == Some(0) {
        emit(
            "Нет активного сетевого интерфейса",
            Status::Critical,
            "Высокая",
            "IP Helper вернул 0 активных интерфейсов вне loopback.".into(),
            "Отключение кабеля, Wi-Fi или адаптера может быть намеренным.",
            "Проверьте, какое подключение должно быть активно.",
            "Снимок отражает состояние на момент проверки.",
        );
    }
    if let Some((v4, v6)) = data.routes
        && (!v4 || !v6)
    {
        emit(
            "Маршрут по умолчанию отсутствует",
            if data.tcp.is_some_and(|(success, _)| success > 0) || data.tls == Some(true) {
                Status::Warning
            } else {
                Status::Inconclusive
            },
            "Высокая",
            format!(
                "IPv4: {}; IPv6: {}.",
                if v4 { "есть" } else { "нет" },
                if v6 { "есть" } else { "нет" }
            ),
            "Сеть может штатно использовать одно семейство или более конкретные маршруты VPN.",
            "Сверьте ожидаемое семейство адресов и подключение VPN.",
            "О наличии связи с выбранными узлами судят по независимым пробам.",
        );
    }
    if let Some((ok, total)) = data.dns
        && total.saturating_sub(ok) >= 2
    {
        let reachable = data.tcp.is_some_and(|(ok, _)| ok > 0);
        emit(
            if reachable {
                "Вероятная проблема DNS"
            } else {
                "Контрольные DNS-запросы неуспешны"
            },
            if reachable {
                Status::Warning
            } else {
                Status::Inconclusive
            },
            if reachable {
                "Средняя"
            } else {
                "Низкая"
            },
            format!(
                "Успешные DNS-запросы: {ok}/{total}, независимый TCP: {}.",
                if reachable {
                    "есть ответ"
                } else {
                    "доступность не подтверждена"
                }
            ),
            "Причиной могут быть клиент DNS, резолвер, маршрутизация или политика фильтрации.",
            "Повторите DNS Lookup для тех же контрольных имён и сравните коды ответов.",
            "Проверялся фиксированный набор имён. Замену DNS измерения сами по себе не обосновывают.",
        );
    }
    if let Some((replies, sent, spread)) = data.gateway {
        if replies == 0 && sent > 0 {
            emit(
                "Шлюз не ответил на ICMP",
                Status::Inconclusive,
                "Низкая",
                format!("ICMP-ответы: {replies}/{sent}."),
                "Маршрутизатор может фильтровать или ограничивать ICMP.",
                "Сопоставьте с TCP и счётчиками выбранного интерфейса.",
                "Тишина ICMP сама по себе не подтверждает неисправность шлюза.",
            );
        }
        if replies >= 3 && spread.is_some_and(|spread| spread >= 30.0) {
            let errors = data.errors_delta.unwrap_or_default();
            emit(
                if errors > 0 {
                    "Возможная проблема локального участка"
                } else {
                    "Вариативность задержки до шлюза"
                },
                Status::Warning,
                if errors > 0 {
                    "Средняя"
                } else {
                    "Низкая"
                },
                format!(
                    "Разброс ICMP {:.1} мс, прирост ошибок интерфейса {errors}.",
                    spread.unwrap_or_default()
                ),
                "Нагрузка Wi-Fi, очереди интерфейса или ограничение ICMP могут дать похожий профиль.",
                "Сравните повторное наблюдение при другой локальной нагрузке.",
                "Короткая серия не определяет причину задержки.",
            );
        }
    }
    if let Some((ok, total)) = data.tcp
        && total > 1
        && ok < total
    {
        let local_stable = data.gateway.is_some_and(|(replies, sent, spread)| {
            replies == sent && sent >= 3 && spread.is_some_and(|v| v < 30.0)
        });
        if ok > 0 {
            emit(
                "Недоступен один контрольный ресурс",
                Status::Warning,
                "Средняя",
                format!("TCP-цели доступны: {ok}/{total}."),
                "Возможны фильтрация порта, политика адресата или проблема отдельного маршрута.",
                "Повторите проверку этого ресурса через некоторое время.",
                "Доступность остальных ресурсов не гарантирует доступность всего Интернета.",
            );
        } else if local_stable {
            emit(
                "Возможная проблема внешнего маршрута",
                Status::Warning,
                "Средняя",
                format!("Шлюз отвечал стабильно, TCP-цели доступны: {ok}/{total}."),
                "Фильтрация VPN, локальная политика или состояние внешней маршрутизации дают сходный результат.",
                "Сопоставьте с состоянием VPN и повторите тест.",
                "Эти данные не определяют, на чьём участке возникла проблема.",
            );
        } else {
            emit(
                "Внешняя доступность не подтверждена",
                Status::Inconclusive,
                "Низкая",
                format!("TCP-цели доступны: {ok}/{total}."),
                "Маршрутизация, фильтрация или недоступность контрольных узлов.",
                "Сопоставьте с интерфейсом, маршрутом и DNS.",
                "Отсутствие ответа на контрольных адресах не доказывает полный обрыв Интернета.",
            );
        }
    }
    if data.tls == Some(false) {
        emit(
            "Доверенное TLS-соединение не подтверждено",
            Status::Warning,
            "Высокая",
            "TLS Inspector не подтвердил доверенное рукопожатие.".into(),
            "Учитывайте конкретную ошибку имени, срока, цепочки, DNS или TCP.",
            "Откройте детали TLS и сравните дату сертификата с системным временем.",
            "Проверка отзыва недоступна. Ошибка TLS сама по себе не доказывает сбой системных часов.",
        );
    }
    if out.is_empty() {
        let confirmed = data.tcp.is_some_and(|(ok, total)| total > 0 && ok == total)
            && data.dns.is_some_and(|(ok, total)| total > 0 && ok == total)
            && data.tls == Some(true);
        out.push(Finding {
            title: if confirmed {
                "Контрольные проверки прошли"
            } else {
                "Недостаточно данных для общего вывода"
            },
            status: if confirmed {
                Status::Healthy
            } else {
                Status::Inconclusive
            },
            confidence: "В пределах выполненных проверок",
            evidence: "Сводка основана на выбранных этапах.".into(),
            alternatives: "Сбой может быть периодическим или относиться к другому ресурсу.",
            action: "При повторении сбоя проведите измерение в момент проблемы.",
            limit: "Нет вывода о непроверенных целях и протоколах.",
        });
    }
    out
}

#[test]
fn icmp_silence_does_not_blame_router_and_dns_needs_independent_tcp() {
    let evidence = Evidence {
        gateway: Some((0, 3, None)),
        dns: Some((0, 2)),
        tcp: Some((2, 2)),
        ..Default::default()
    };
    let findings = evaluate(&evidence);
    assert!(findings.iter().any(|f| f.title == "Вероятная проблема DNS"));
    assert!(
        findings
            .iter()
            .any(|f| f.title.contains("ICMP") && f.status == Status::Inconclusive)
    );
    assert!(findings.iter().all(|f| f.status != Status::Critical));
    let incomplete = Evidence {
        dns: Some((0, 2)),
        ..Default::default()
    };
    assert_eq!(evaluate(&incomplete)[0].status, Status::Inconclusive);
    assert_eq!(
        overall([Status::Healthy, Status::NotTested], &evaluate(&incomplete)),
        Status::Inconclusive
    );
    assert_eq!(
        overall(
            [Status::Unavailable, Status::NotTested],
            &evaluate(&incomplete)
        ),
        Status::Unavailable
    );
}

#[test]
fn offline_and_partial_targets_use_independent_signals() {
    let offline = Evidence {
        interfaces: Some(0),
        routes: Some((false, false)),
        ..Default::default()
    };
    assert_eq!(evaluate(&offline)[0].status, Status::Critical);
    let partial = Evidence {
        interfaces: Some(2),
        routes: Some((true, true)),
        tcp: Some((1, 2)),
        ..Default::default()
    };
    assert!(
        evaluate(&partial)
            .iter()
            .any(|f| f.title == "Недоступен один контрольный ресурс")
    );
    let noisy = Evidence {
        gateway: Some((3, 3, Some(47.))),
        errors_delta: Some(2),
        ..Default::default()
    };
    assert!(
        evaluate(&noisy)
            .iter()
            .any(|f| f.title == "Возможная проблема локального участка")
    );
}

#[test]
fn missing_default_route_with_independent_success_is_not_critical() {
    let evidence = Evidence {
        interfaces: Some(1),
        routes: Some((false, false)),
        tcp: Some((2, 2)),
        tls: Some(true),
        ..Default::default()
    };
    let local = local_status(1, evidence.routes);
    assert_eq!(local, Status::Inconclusive);
    let findings = evaluate(&evidence);
    assert!(
        findings
            .iter()
            .any(|finding| finding.title.contains("Маршрут по умолчанию"))
    );
    assert_eq!(
        overall([local, Status::Healthy], &findings),
        Status::Warning
    );
    assert_eq!(local_status(0, evidence.routes), Status::Critical);
    assert_eq!(
        overall(
            [Status::Critical],
            &evaluate(&Evidence {
                interfaces: Some(0),
                ..evidence
            })
        ),
        Status::Critical
    );
}
