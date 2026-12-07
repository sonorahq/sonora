use std::collections::HashMap;

use gpui::{App, Entity};

use state::{AppSettings, FilterValue};
use ui::{Filter, FilterChange, Listing, Sorting, TableDelegate, TableSource};

/// Where a table's column layout, sort and filters are kept in `AppSettings`. The layout lives
/// under `layout` and the sort and filters under `sort`, which tells apart tables that share
/// columns but sort on their own, like the detail page's playlists and albums.
#[derive(Clone, Copy)]
pub(crate) struct TableMemory<'a> {
    pub layout: &'a str,
    pub sort: &'a str,
}

impl<'a> TableMemory<'a> {
    /// A table whose layout, sort and filters all live under the one `key`.
    pub(crate) fn of(key: &'a str) -> Self {
        Self {
            layout: key,
            sort: key,
        }
    }

    /// Gives a table being built its stored layout and sort. A table with no sort stored keeps
    /// the one it was built with.
    pub(crate) fn recall<S: TableSource>(
        self,
        settings: &Entity<AppSettings>,
        delegate: &mut TableDelegate<S>,
        cx: &App,
    ) {
        let settings = settings.read(cx);
        delegate.set_layout(settings.table(self.layout), cx);
        if let Some(sorting) = settings.sorting(self.sort) {
            delegate.set_sorting(sorting, cx);
        }
    }

    /// The stored sort, `None` for a table left unsorted or with no sort stored.
    pub(crate) fn sorting(self, settings: &Entity<AppSettings>, cx: &App) -> Option<Sorting> {
        settings.read(cx).sorting(self.sort).flatten()
    }

    /// Saves the table's layout, sort and filters as they stand now.
    pub(crate) fn store(self, settings: &Entity<AppSettings>, table: &dyn Listing, cx: &mut App) {
        let layout = table.layout(cx);
        let sorting = table.sorting(cx);
        let axes = table.filters(cx);

        settings.update(cx, |settings, cx| {
            settings.set_table(self.layout, layout, cx);
            settings.set_sorting(self.sort, sorting, cx);
            let filters = merged(axes, settings.filters(self.sort).unwrap_or_default());
            settings.set_filters(self.sort, filters, cx);
        });
    }

    /// Applies the stored filters the table has not narrowed itself yet. Ranges clamp to the
    /// current bounds, so a span saved before its rows arrived still lands, while one the
    /// library outgrew stays whole instead of filtering everything out. Stored keys the table no
    /// longer names are ignored.
    pub(crate) fn restore(self, settings: &Entity<AppSettings>, table: &dyn Listing, cx: &mut App) {
        let Some(stored) = settings.read(cx).filters(self.sort) else {
            return;
        };
        for axis in table.filters(cx) {
            match axis {
                Filter::Range(axis) => {
                    let Some(FilterValue::Range(low, high)) = stored.get(axis.key) else {
                        continue;
                    };
                    let value = (
                        low.clamp(axis.bounds.0, axis.bounds.1),
                        high.clamp(axis.bounds.0, axis.bounds.1),
                    );
                    if value != axis.bounds {
                        table.filter(FilterChange::Range(axis.key, value), cx);
                    }
                }
                Filter::Flag(axis) => {
                    let Some(FilterValue::Flag(on)) = stored.get(axis.key) else {
                        continue;
                    };
                    if *on != axis.on {
                        table.filter(FilterChange::Flag(axis.key, *on), cx);
                    }
                }
            }
        }
    }
}

/// Merges the current axes into the stored ones: a narrowed axis upserts its key, a whole one
/// drops it, and an axis the table does not name right now leaves storage alone. That last
/// rule is what keeps a saved year span alive while its rows are still loading, and resetting
/// a table clears its entry on the next store.
fn merged(
    axes: Vec<Filter>,
    mut stored: HashMap<String, FilterValue>,
) -> HashMap<String, FilterValue> {
    for axis in axes {
        match axis {
            Filter::Range(axis) if axis.whole() => {
                stored.remove(axis.key);
            }
            Filter::Range(axis) => {
                stored.insert(
                    axis.key.to_owned(),
                    FilterValue::Range(axis.value.0, axis.value.1),
                );
            }
            Filter::Flag(axis) if axis.on => {
                stored.insert(axis.key.to_owned(), FilterValue::Flag(true));
            }
            Filter::Flag(axis) => {
                stored.remove(axis.key);
            }
        }
    }
    stored
}
