use gpui::{App, Entity};

use state::{AppSettings, FilterValue};
use ui::{Filter, FilterChange, Listing, Sorting, TableDelegate, TableSource};

/// Settings keys for a table's layout and its sort and filters.
/// Separate keys let albums and playlists share columns while sorting independently.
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

    /// Saves layout, sort and filters, retaining stored axes absent while rows load.
    /// A whole axis removes its stored filter.
    pub(crate) fn store(self, settings: &Entity<AppSettings>, table: &dyn Listing, cx: &mut App) {
        let layout = table.layout(cx);
        let sorting = table.sorting(cx);
        let axes = table.filters(cx);

        settings.update(cx, |settings, cx| {
            settings.set_table(self.layout, layout, cx);
            settings.set_sorting(self.sort, sorting, cx);
            let mut filters = settings.filters(self.sort).unwrap_or_default();
            for axis in axes {
                match axis {
                    Filter::Range(axis) if axis.whole() => {
                        filters.remove(axis.key);
                    }
                    Filter::Range(axis) => {
                        filters.insert(
                            axis.key.to_owned(),
                            FilterValue::Range(axis.value.0, axis.value.1),
                        );
                    }
                    Filter::Flag(axis) if axis.on => {
                        filters.insert(axis.key.to_owned(), FilterValue::Flag(true));
                    }
                    Filter::Flag(axis) => {
                        filters.remove(axis.key);
                    }
                }
            }
            settings.set_filters(self.sort, filters, cx);
        });
    }

    /// Restores known filters, clamping ranges to current bounds.
    /// A range covering all current rows stays unfiltered as the library grows.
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
