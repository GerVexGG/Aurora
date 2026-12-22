use super::background_load::Metrics;
use serde::Serialize;

#[derive(Clone, Copy, Serialize)]
pub(super) struct Finding {
    pub kind: &'static str,
    pub description: &'static str,
    pub evidence: f64,
    pub unit: &'static str,
    pub duration_ms: u64,
    pub confidence: &'static str,
    pub explanations: &'static str,
    pub limits: &'static str,
    pub recommendation: &'static str,
}

#[derive(Default)]
struct Growth {
    initial: Option<f64>,
    prior: Option<f64>,
    elapsed: u64,
    increases: usize,
    change: f64,
    best: (f64, u64),
}

impl Growth {
    fn observe(&mut self, value: Option<f64>, elapsed: u64) {
        let reset = self
            .prior
            .zip(value)
            .is_none_or(|(last, now)| now < last || elapsed == 0);
        if reset {
            self.initial = value;
            self.increases = 0;
            self.elapsed = 0;
        } else {
            self.elapsed += elapsed;
            if value > self.prior {
                self.increases += 1;
            }
        }
        self.prior = value;
        self.change = value
            .zip(self.initial)
            .map_or(0.0, |(now, first)| now - first);
        if self.elapsed >= 30_000 && self.increases >= 3 && self.change > self.best.0 {
            self.best = (self.change, self.elapsed);
        }
    }
}

#[derive(Default)]
pub(super) struct Behavior {
    cpu_run: u64,
    cpu_max_run: u64,
    cpu_spike_run: u64,
    cpu_spike_lower_bound: bool,
    short_spikes: usize,
    io_run: u64,
    io_max_run: u64,
    memory: Growth,
    handles: Growth,
    threads: Growth,
}

impl Behavior {
    pub fn observe(&mut self, _at: u64, elapsed: u64, value: Metrics) {
        self.cpu_run = if value.cpu.is_some_and(|v| v >= 20.0) {
            self.cpu_run + elapsed
        } else {
            0
        };
        self.cpu_max_run = self.cpu_max_run.max(self.cpu_run);
        match value.cpu {
            Some(cpu) if cpu >= 35.0 => self.cpu_spike_run += elapsed,
            Some(_) => {
                if self.cpu_spike_lower_bound && (1..=6_000).contains(&self.cpu_spike_run) {
                    self.short_spikes += 1;
                }
                self.cpu_spike_lower_bound = true;
                self.cpu_spike_run = 0;
            }
            None => {
                self.cpu_spike_lower_bound = false;
                self.cpu_spike_run = 0;
            }
        }
        self.io_run = if value
            .read_rate
            .zip(value.write_rate)
            .is_some_and(|(r, w)| r + w >= 10.0 * 1024.0 * 1024.0)
        {
            self.io_run + elapsed
        } else {
            0
        };
        self.io_max_run = self.io_max_run.max(self.io_run);
        self.memory.observe(value.private_bytes, elapsed);
        self.handles.observe(value.handles, elapsed);
        self.threads.observe(value.threads, elapsed);
    }

    pub fn finish(self, duration: u64, covered: u64, launches: usize) -> Vec<Finding> {
        let mut findings = Vec::new();
        let mut add = |kind,
                       description,
                       evidence,
                       unit,
                       duration_ms,
                       confidence,
                       explanations,
                       limits,
                       recommendation| {
            findings.push(Finding {
                kind,
                description,
                evidence,
                unit,
                duration_ms,
                confidence,
                explanations,
                limits,
                recommendation,
            });
        };
        if self.cpu_max_run >= 30_000 {
            add(
                "sustained_cpu",
                "Длительная нагрузка ЦП ≥ 20%",
                20.0,
                "%",
                self.cpu_max_run,
                "Высокая",
                "Вычисления, обработка данных или фоновая задача.",
                "Порог относится ко всему ЦП. Измерение показывает совпадение по времени.",
                "Сопоставьте интервал с активностью приложения.",
            );
        }
        if self.short_spikes > 0 {
            add(
                "cpu_spikes",
                "Краткие пики ЦП ≥ 35%",
                self.short_spikes as f64,
                "пиков",
                duration,
                "Средняя",
                "Пакетная обработка, запуск задачи или периодическое обновление.",
                "Одиночный интервал опроса может сгладить пик.",
                "Повторите сравнение на более длинном наблюдении.",
            );
        }
        if self.io_max_run >= 10_000 {
            add(
                "io_activity",
                "Повышенная активность I/O ≥ 10 МиБ/с",
                10.0,
                "МиБ/с",
                self.io_max_run,
                "Высокая",
                "Загрузка данных, синхронизация или операции с устройствами.",
                "Счётчики относятся к процессу и включают разные виды I/O.",
                "Сопоставьте интервал с действиями приложения.",
            );
        }
        for (kind, name, growth, threshold, unit) in [
            (
                "private_growth",
                "Рост выделенной частной памяти",
                self.memory,
                16_777_216.0,
                "байт",
            ),
            (
                "handle_growth",
                "Рост количества дескрипторов",
                self.handles,
                32.0,
                "дескрипторов",
            ),
            (
                "thread_growth",
                "Рост количества потоков",
                self.threads,
                4.0,
                "потоков",
            ),
        ] {
            if growth.best.0 >= threshold {
                add(
                    kind,
                    name,
                    growth.best.0,
                    unit,
                    growth.best.1,
                    "Средняя",
                    "Рост рабочей нагрузки, кеширование или создание рабочих объектов.",
                    "Проверяется непрерывный участок. Для вывода об утечке требуется отдельное исследование.",
                    "Проверьте, как меняется показатель после завершения работы приложения.",
                );
            }
        }
        if launches >= 3 {
            add(
                "reappearances",
                "Несколько запусков с одинаковым именем образа",
                launches as f64,
                "экземпляров",
                duration,
                "Низкая",
                "Параллельные экземпляры, рабочие процессы или повторный запуск.",
                "Совпадение имени не устанавливает принадлежность к одному приложению и причину завершения.",
                "Сверьте время запуска и связи в App Manager.",
            );
        }
        if duration >= 3_000 && covered * 2 < duration {
            add(
                "coverage",
                "Недостаточное покрытие наблюдения",
                covered as f64 / 1_000.0,
                "с",
                duration,
                "Высокая",
                "Недоступные счётчики, завершение процесса или интервалы между снимками.",
                "Пропуски исключены из средних и накопленных дельт.",
                "Повторите запись и проверьте доступность метрик.",
            );
        }
        findings
    }
}
