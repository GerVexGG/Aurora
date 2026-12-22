use super::{files::*, hashing};
use crate::{
    aurora_core::{
        contracts::{Error, Outcome},
        operations::{Done, Ticket},
    },
    storage_index::StorageIndex,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    io::{Seek, SeekFrom},
    time::Instant,
};

const SIZE_LIMIT: usize = 500_000;
const CANDIDATE_LIMIT: usize = 160_000;
const ID_BUDGET: usize = 16 * 1024 * 1024;

#[derive(Clone)]
struct Candidate {
    id: String,
    stamp: Stamp,
}

struct Group {
    size: u64,
    sha: [u8; 32],
    members: Vec<Candidate>,
    reclaimable: u64,
}

#[derive(Clone, Serialize)]
pub(crate) struct Summary {
    pub(crate) scan_id: u64,
    pub(crate) result_id: String,
    pub index_partial: bool,
    pub indexed_files: u64,
    pub candidates: u64,
    pub hard_links: u64,
    pub groups: usize,
    pub copies: u64,
    pub reclaimable_bytes: u64,
    pub read_bytes: u64,
    pub elapsed_ms: u64,
    pub limited: u64,
    pub skipped: Skips,
}

pub(super) struct Dataset {
    groups: Vec<Group>,
    pub summary: Summary,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Sort {
    #[default]
    Reclaimable,
    Size,
    Copies,
}

#[derive(Serialize)]
pub(crate) struct Page {
    total: usize,
    groups: Vec<GroupHeader>,
}

#[derive(Serialize)]
struct GroupHeader {
    key: usize,
    copies: usize,
    size: u64,
    reclaimable_bytes: u64,
    sha256: String,
    representative: FileRow,
}

impl Dataset {
    pub(super) fn page(
        &self,
        index: &StorageIndex,
        query: &str,
        sort: Sort,
        offset: usize,
    ) -> Result<Page, Error> {
        let query = query.trim().to_lowercase();
        if query.chars().count() > 120 || offset > CANDIDATE_LIMIT {
            return Err(Error::invalid(SOURCE, "Параметры страницы недопустимы."));
        }
        let measure = |group: &Group| match sort {
            Sort::Reclaimable => group.reclaimable,
            Sort::Size => group.size,
            Sort::Copies => group.members.len() as u64,
        };
        let mut filtered: Vec<_> = self
            .groups
            .iter()
            .enumerate()
            .filter(|(_, group)| {
                query.is_empty()
                    || group.members.iter().any(|member| {
                        index.file_path(&member.id).is_some_and(|(path, _)| {
                            path.to_string_lossy().to_lowercase().contains(&query)
                        })
                    })
            })
            .collect();
        filtered.sort_unstable_by(|(a_id, a), (b_id, b)| {
            measure(b).cmp(&measure(a)).then_with(|| a_id.cmp(b_id))
        });
        let total = filtered.len();
        let groups = filtered
            .into_iter()
            .skip(offset)
            .take(30)
            .filter_map(|(key, group)| {
                let first = &group.members[0];
                let (path, _) = index.file_path(&first.id)?;
                Some(GroupHeader {
                    key,
                    copies: group.members.len(),
                    size: group.size,
                    reclaimable_bytes: group.reclaimable,
                    sha256: hashing::hex(&group.sha),
                    representative: row(&path, &first.id, first.stamp),
                })
            })
            .collect();
        Ok(Page { total, groups })
    }

    pub(super) fn write_report(
        &self,
        index: &StorageIndex,
        ticket: &Ticket,
        output: &mut impl std::io::Write,
    ) -> Result<(), Error> {
        use crate::aurora_core::reports::write_csv_record;
        write_csv_record(
            output,
            &[
                "Группа",
                "SHA-256",
                "Размер файла, байты",
                "Оценка группы, байты",
                "Путь",
                "Изменён, Unix мс",
                "Частичный результат",
            ],
        )?;
        let partial = if self.summary.index_partial
            || self.summary.skipped.total() + self.summary.limited > 0
        {
            "да"
        } else {
            "нет"
        };
        for (position, group) in self.groups.iter().enumerate() {
            let key = (position + 1).to_string();
            let hash = hashing::hex(&group.sha);
            let size = group.size.to_string();
            let bytes = group.reclaimable.to_string();
            for member in &group.members {
                cancelled(ticket)?;
                let (path, _) = resolve(index, &member.id)?;
                let modified = member
                    .stamp
                    .modified
                    .map(|date| date.to_string())
                    .unwrap_or_default();
                write_csv_record(
                    output,
                    &[
                        &key,
                        &hash,
                        &size,
                        &bytes,
                        &path.to_string_lossy(),
                        &modified,
                        partial,
                    ],
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn member_stamp(&self, key: usize, id: &str) -> Result<Stamp, Error> {
        self.groups
            .get(key)
            .and_then(|group| group.members.iter().find(|member| member.id == id))
            .map(|member| member.stamp)
            .ok_or_else(|| Error::invalid(SOURCE, "Файл отсутствует в группе."))
    }

    pub(super) fn members(
        &self,
        index: &StorageIndex,
        key: usize,
        offset: usize,
    ) -> Result<Vec<FileRow>, Error> {
        let group = self
            .groups
            .get(key)
            .ok_or_else(|| Error::invalid(SOURCE, "Группа отсутствует в результате."))?;
        Ok(group
            .members
            .iter()
            .skip(offset)
            .take(40)
            .filter_map(|item| {
                let (path, _) = index.file_path(&item.id)?;
                Some(row(&path, &item.id, item.stamp))
            })
            .collect())
    }
}

type Buckets = HashMap<(u64, [u8; 32]), Vec<Candidate>>;

pub(super) fn find(
    index: &StorageIndex,
    scan_id: u64,
    ticket: &Ticket,
) -> Result<Done<Dataset>, Error> {
    let start = Instant::now();
    let (mut indexed_files, mut limited, mut candidates, mut hard_links, mut read_bytes) =
        (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut skipped = Skips::default();
    let mut size_counts = HashMap::<u64, u32>::new();
    ticket.progress("Группировка по размеру", None);
    index.visit_entries(|_, _, indexed| {
        let size = indexed.bytes;
        cancelled(ticket)?;
        indexed_files += 1;
        if let Some(count) = size_counts.get_mut(&size) {
            *count = count.saturating_add(1);
        } else if size_counts.len() < SIZE_LIMIT {
            size_counts.insert(size, 1);
        } else {
            limited += 1;
        }
        Ok(())
    })?;

    ticket.progress("Частичные хеши", None);
    let mut partial = Buckets::new();
    let mut physical = HashSet::new();
    let mut id_bytes = 0usize;
    index.visit_entries(|path, id, indexed| {
        let size = indexed.bytes;
        cancelled(ticket)?;
        if size_counts.get(&size).copied().unwrap_or(0) < 2 {
            return Ok(());
        }
        if candidates >= CANDIDATE_LIMIT as u64 || id_bytes.saturating_add(id.len()) > ID_BUDGET {
            limited += 1;
            return Ok(());
        }
        let (mut file, stamp) = match open(path, indexed, None) {
            Ok(pair) => pair,
            Err(err) => return skipped.record(err),
        };
        if !physical.insert(stamp.identity) {
            hard_links += 1;
            return Ok(());
        }
        // Bound identities even if every subsequent read fails.
        candidates += 1;
        let digest = match hashing::partial(&mut file, stamp, &mut read_bytes, ticket) {
            Ok(hash) => hash,
            Err(err) => return skipped.record(err),
        };
        id_bytes += id.len();
        partial.entry((size, digest)).or_default().push(Candidate {
            id: id.into(),
            stamp,
        });
        Ok(())
    })?;

    ticket.progress("Полные хеши SHA‑256", None);
    let mut full = Buckets::new();
    for ((size, _), bucket) in partial.into_iter().filter(|(_, group)| group.len() > 1) {
        for item in bucket {
            cancelled(ticket)?;
            let result = (|| {
                let (path, indexed) = resolve(index, &item.id)?;
                let (mut file, stamp) = open(&path, indexed, Some(item.stamp))?;
                hashing::stream(&mut file, stamp, &mut read_bytes, ticket, |_| {})
            })();
            match result {
                Ok(digest) => full.entry((size, digest)).or_default().push(item),
                Err(err) => skipped.record(err)?,
            }
        }
    }

    ticket.progress("Побайтовое подтверждение", None);
    let mut groups = Vec::new();
    for ((size, sha), mut bucket) in full.into_iter().filter(|(_, group)| group.len() > 1) {
        cancelled(ticket)?;
        let Some(first) = bucket.pop() else { continue };
        let anchor = resolve(index, &first.id)
            .and_then(|(path, indexed)| open(&path, indexed, Some(first.stamp)));
        let (mut anchor, anchor_stamp) = match anchor {
            Ok(pair) => pair,
            Err(err) => {
                skipped.record(err)?;
                skipped.other += bucket.len() as u64;
                continue;
            }
        };
        let mut members = vec![first];
        for item in bucket {
            cancelled(ticket)?;
            let result = (|| {
                let (path, indexed) = resolve(index, &item.id)?;
                let (mut file, stamp) = open(&path, indexed, Some(item.stamp))?;
                anchor
                    .seek(SeekFrom::Start(0))
                    .map_err(|err| file_error(&err))?;
                hashing::equal(
                    (&mut anchor, anchor_stamp),
                    (&mut file, stamp),
                    &mut read_bytes,
                    ticket,
                )
            })();
            match result {
                Ok(true) => members.push(item),
                Ok(false) => skipped.other += 1,
                Err(err) => skipped.record(err)?,
            }
        }
        if let Err(err) = verify(&anchor, anchor_stamp) {
            skipped.record(err)?;
            skipped.other += members.len().saturating_sub(1) as u64;
            continue;
        }
        if members.len() > 1 {
            members.sort_unstable_by(|a, b| a.id.cmp(&b.id));
            let single_link = members
                .iter()
                .filter(|member| member.stamp.links == 1)
                .count();
            let removable = single_link.min(members.len() - 1);
            groups.push(Group {
                size,
                sha,
                members,
                reclaimable: size.saturating_mul(removable as u64),
            });
        }
    }
    groups.sort_unstable_by(|a, b| {
        b.reclaimable
            .cmp(&a.reclaimable)
            .then_with(|| a.sha.cmp(&b.sha))
    });
    ticket.freeze("Публикация результата")?;
    let summary = Summary {
        scan_id,
        result_id: ticket.id().into(),
        index_partial: index.is_partial,
        indexed_files,
        candidates,
        hard_links,
        groups: groups.len(),
        copies: groups.iter().map(|group| group.members.len() as u64).sum(),
        reclaimable_bytes: groups
            .iter()
            .fold(0u64, |size, group| size.saturating_add(group.reclaimable)),
        read_bytes,
        elapsed_ms: start.elapsed().as_millis() as u64,
        limited,
        skipped,
    };
    let outcome = Outcome::counts(
        "Поиск точных дубликатов завершён.",
        indexed_files,
        summary.skipped.total() + limited,
        Some(read_bytes),
    );
    let warnings = [
        (true, super::files::INDEX_SCOPE),
        (summary.index_partial, "В исходном снимке есть пропуски."),
        (
            summary.skipped.total() > 0,
            "Часть файлов не удалось безопасно проверить.",
        ),
        (
            limited > 0,
            "Достигнут лимит кандидатов. Результат частичный.",
        ),
    ]
    .into_iter()
    .filter(|(condition, _)| *condition)
    .map(|(_, text)| text.into())
    .collect();
    Ok(Done {
        value: Dataset { groups, summary },
        result: outcome,
        warnings,
    })
}
