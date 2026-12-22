use super::{
    files::{self, FileRow, SOURCE, Skips, Stamp},
    image_cache::ImageCache,
    image_hash::{self, Fingerprint, Format},
};
use crate::{
    aurora_core::{
        contracts::{Error, Outcome},
        operations::{Done, Ticket},
        reports::write_csv_record,
    },
    storage_index::StorageIndex,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    io::Write,
    time::Instant,
};

const MAX_CANDIDATES: usize = 16_000;
const MAX_VISITS: usize = 4_000_000;

#[derive(Clone, Copy)]
struct Match {
    index: usize,
    distance: u32,
}

#[derive(Default)]
struct Tree(Vec<Node>);
struct Node {
    hash: u128,
    anchor: usize,
    children: BTreeMap<u32, usize>,
}
impl Tree {
    fn nearest(
        &self,
        hash: u128,
        threshold: u32,
        work: &mut usize,
        ticket: &Ticket,
    ) -> Result<Option<Match>, Error> {
        if self.0.is_empty() {
            return Ok(None);
        }
        let mut pending = vec![0];
        let mut best: Option<Match> = None;
        while let Some(id) = pending.pop() {
            *work += 1;
            if (*work).is_multiple_of(1024) {
                files::cancelled(ticket)?;
            }
            if *work >= MAX_VISITS {
                break;
            }
            let node = &self.0[id];
            let distance = (node.hash ^ hash).count_ones();
            if distance <= threshold
                && best.is_none_or(|prev| (distance, node.anchor) < (prev.distance, prev.index))
            {
                best = Some(Match {
                    index: node.anchor,
                    distance,
                });
            }
            let radius = best.map_or(threshold, |entry| entry.distance);
            pending.extend(
                node.children
                    .range(distance.saturating_sub(radius)..=distance + radius)
                    .map(|(_, child)| *child),
            );
        }
        Ok(best)
    }
    fn insert(&mut self, hash: u128, anchor: usize) {
        let mut id = 0;
        while id < self.0.len() {
            let distance = (self.0[id].hash ^ hash).count_ones();
            if let Some(&child) = self.0[id].children.get(&distance) {
                id = child;
            } else {
                let next = self.0.len();
                self.0[id].children.insert(distance, next);
                break;
            }
        }
        self.0.push(Node {
            hash,
            anchor,
            children: BTreeMap::new(),
        });
    }
}

struct Image {
    id: String,
    stamp: Stamp,
    fingerprint: Fingerprint,
    distance: u32,
}

#[derive(Clone, Serialize)]
pub(crate) struct Summary {
    pub scan_id: u64,
    pub result_id: String,
    pub threshold: u32,
    pub scope: String,
    pub considered: usize,
    pub processed: usize,
    pub groups: usize,
    pub limited: usize,
    pub unsupported: usize,
    pub oversized: usize,
    pub unreadable: usize,
    pub skips: Skips,
    pub partial_index: bool,
    pub elapsed_ms: u128,
    pub decode_ms: u128,
    pub match_ms: u128,
    pub cache_hits: usize,
    pub cache_entries: usize,
}
impl Summary {
    fn errors(&self) -> usize {
        self.limited
            + self.unsupported
            + self.oversized
            + self.unreadable
            + self.skips.total() as usize
    }
}
pub(super) struct Results {
    pub summary: Summary,
    groups: Vec<Vec<Image>>,
    // Global map bounds verification of on-demand preview to the result's members.
    positions: HashMap<String, (usize, usize)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Sort {
    Similarity,
    Size,
    Count,
}

#[derive(Deserialize)]
pub(crate) struct Filter {
    pub query: String,
    pub format: Option<Format>,
    pub sort: Sort,
    pub offset: usize,
}
#[derive(Serialize)]
pub(crate) struct Row {
    #[serde(flatten)]
    file: FileRow,
    width: u32,
    height: u32,
    format: Format,
    distance: u32,
}
#[derive(Serialize)]
struct Group {
    key: usize,
    representative: Row,
    count: usize,
    max_distance: u32,
    total_bytes: u64,
}
#[derive(Serialize)]
pub(crate) struct Page {
    groups: Vec<Group>,
    total: usize,
}

impl Results {
    pub(super) fn stamp(&self, id: &str) -> Result<Stamp, Error> {
        self.positions
            .get(id)
            .map(|&(group, index)| self.groups[group][index].stamp)
            .ok_or_else(|| Error::invalid(SOURCE, "Изображение отсутствует в результате."))
    }
    fn row(index: &StorageIndex, image: &Image) -> Option<Row> {
        let (path, _) = index.file_path(&image.id)?;
        let Fingerprint {
            width,
            height,
            format,
            ..
        } = image.fingerprint;
        Some(Row {
            file: files::row(&path, &image.id, image.stamp),
            width,
            height,
            format,
            distance: image.distance,
        })
    }
    pub(super) fn page(&self, index: &StorageIndex, filter: Filter) -> Result<Page, Error> {
        if filter.query.len() > 512 || filter.offset > MAX_CANDIDATES {
            return Err(Error::invalid(SOURCE, "Недопустимый фильтр изображений."));
        }
        let query = filter.query.trim().to_lowercase();
        let mut rows: Vec<_> = self
            .groups
            .iter()
            .enumerate()
            .filter_map(|(key, members)| {
                if !members.iter().any(|member| {
                    filter
                        .format
                        .is_none_or(|format| format == member.fingerprint.format)
                        && (query.is_empty()
                            || index.file_path(&member.id).is_some_and(|(path, _)| {
                                path.to_string_lossy().to_lowercase().contains(&query)
                            }))
                }) {
                    return None;
                }
                let distance = members
                    .iter()
                    .map(|member| member.distance)
                    .max()
                    .unwrap_or_default();
                let bytes = members.iter().map(|member| member.stamp.size).sum::<u64>();
                Some((key, members, distance, bytes))
            })
            .collect();
        rows.sort_unstable_by_key(|(key, members, distance, bytes)| match filter.sort {
            Sort::Similarity => (u64::from(*distance), *key),
            Sort::Size => (u64::MAX - bytes, *key),
            Sort::Count => (u64::MAX - members.len() as u64, *key),
        });
        let total = rows.len();
        let groups = rows
            .into_iter()
            .skip(filter.offset)
            .take(16)
            .filter_map(|(key, members, max_distance, total_bytes)| {
                Some(Group {
                    key,
                    representative: Self::row(index, &members[0])?,
                    count: members.len(),
                    max_distance,
                    total_bytes,
                })
            })
            .collect();
        Ok(Page { groups, total })
    }
    pub(super) fn members(
        &self,
        index: &StorageIndex,
        group: usize,
        offset: usize,
    ) -> Result<Vec<Row>, Error> {
        let members = self
            .groups
            .get(group)
            .ok_or_else(|| Error::invalid(SOURCE, "Группа изображений отсутствует."))?;
        Ok(members
            .iter()
            .skip(offset)
            .take(12)
            .filter_map(|image| Self::row(index, image))
            .collect())
    }
    pub(super) fn export(
        &self,
        index: &StorageIndex,
        ticket: &Ticket,
        output: &mut impl Write,
    ) -> Result<(), Error> {
        write_csv_record(
            output,
            &[
                "Группа",
                "Путь",
                "Формат",
                "Ширина",
                "Высота",
                "Байты",
                "Расстояние dHash/128 до представителя",
            ],
        )?;
        for (group, members) in self.groups.iter().enumerate() {
            for member in members {
                files::cancelled(ticket)?;
                let (path, _) = files::resolve(index, &member.id)?;
                let fp = member.fingerprint;
                write_csv_record(
                    output,
                    &[
                        &(group + 1).to_string(),
                        &path.to_string_lossy(),
                        fp.format.label(),
                        &fp.width.to_string(),
                        &fp.height.to_string(),
                        &member.stamp.size.to_string(),
                        &member.distance.to_string(),
                    ],
                )?;
            }
        }
        Ok(())
    }
}

pub(super) fn search(
    index: &StorageIndex,
    cache: &ImageCache,
    scan_id: u64,
    scope: String,
    threshold: u32,
    ticket: &Ticket,
) -> Result<Done<Results>, Error> {
    if threshold > 20 || !index.has_folder(&scope) {
        return Err(Error::invalid(
            SOURCE,
            "Допустимое расстояние dHash от 0 до 20. Выберите папку из текущего снимка.",
        ));
    }
    let started = Instant::now();
    let folder = format!("{scope}.");
    let direct = format!("{scope}/");
    let mut summary = Summary {
        scan_id,
        result_id: ticket.id().into(),
        threshold,
        scope,
        considered: 0,
        processed: 0,
        groups: 0,
        limited: 0,
        unsupported: 0,
        oversized: 0,
        unreadable: 0,
        skips: Skips::default(),
        partial_index: index.is_partial,
        elapsed_ms: 0,
        decode_ms: 0,
        match_ms: 0,
        cache_hits: 0,
        cache_entries: 0,
    };
    let mut items = Vec::new();
    let mut id_bytes = 0usize;
    let mut decode = std::time::Duration::ZERO;
    ticket.progress("Декодирование и dHash", None);
    index.visit_entries(|path, id, indexed| {
        files::cancelled(ticket)?;
        if (!summary.scope.is_empty() && !id.starts_with(&folder) && !id.starts_with(&direct))
            || !image_hash::candidate(path)
        {
            return Ok(());
        }
        summary.considered += 1;
        if summary.considered > MAX_CANDIDATES || id_bytes + id.len() > 8 * 1024 * 1024 {
            summary.limited += 1;
            return Ok(());
        }
        id_bytes += id.len();
        let (file, stamp) = match files::open(path, indexed, None) {
            Ok(value) => value,
            Err(error) => return summary.skips.record(error),
        };
        let value = if let Some(value) = cache.hash(stamp) {
            files::verify(&file, stamp).map(|()| {
                summary.cache_hits += 1;
                value
            })
        } else {
            let start = Instant::now();
            let value = image_hash::guarded(|| {
                files::cancelled(ticket)?;
                image_hash::fingerprint(&file, stamp)
            });
            decode += start.elapsed();
            if let Ok(value) = value {
                cache.put_hash(stamp, value);
            }
            value
        };
        match value {
            Ok(fingerprint) => items.push(Image {
                id: id.into(),
                stamp,
                fingerprint,
                distance: 0,
            }),
            Err(error) => match error.code.as_str() {
                "image_limit" => summary.oversized += 1,
                "image_unsupported" => summary.unsupported += 1,
                "image_read" => summary.unreadable += 1,
                _ => summary.skips.record(error)?,
            },
        }
        Ok(())
    })?;
    summary.decode_ms = decode.as_millis();
    summary.processed = items.len();
    summary.cache_entries = cache.hash_count();
    ticket.progress("Поиск ближайших dHash", None);
    let started_matching = Instant::now();
    let mut tree = Tree::default();
    let mut work = 0;
    let mut groups: Vec<Vec<Image>> = Vec::new();
    for mut image in items {
        files::cancelled(ticket)?;
        let nearby = tree.nearest(image.fingerprint.hash, threshold, &mut work, ticket)?;
        if work >= MAX_VISITS {
            summary.limited += 1;
            continue;
        }
        if let Some(nearest) = nearby {
            image.distance = nearest.distance;
            groups[nearest.index].push(image);
        } else {
            tree.insert(image.fingerprint.hash, groups.len());
            groups.push(vec![image]);
        }
    }
    groups.retain(|members| members.len() > 1);
    let positions = groups
        .iter()
        .enumerate()
        .flat_map(|(group, members)| {
            members
                .iter()
                .enumerate()
                .map(move |(position, image)| (image.id.clone(), (group, position)))
        })
        .collect();
    summary.match_ms = started_matching.elapsed().as_millis();
    summary.groups = groups.len();
    summary.elapsed_ms = started.elapsed().as_millis();
    let mut warnings = vec![files::INDEX_SCOPE.into()];
    if summary.errors() > 0 || summary.partial_index {
        warnings.push("Часть изображений или путей не обработана.".into());
    }
    let result = Outcome::counts(
        "Поиск похожих изображений завершён.",
        summary.processed as u64,
        summary.errors() as u64,
        None,
    );
    ticket.freeze("Публикация совпадений")?;
    Ok(Done {
        value: Results {
            summary,
            groups,
            positions,
        },
        result,
        warnings,
    })
}
