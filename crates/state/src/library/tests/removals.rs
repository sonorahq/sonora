use super::*;

#[gpui::test]
fn removing_held_playlist_rows_again_does_not_change_the_count(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("music");
    std::fs::create_dir(&folder).unwrap();
    let cache = storage::Cache::at(root.path().join("cache.sqlite"));
    let local = Arc::new(local::LocalProvider::new(
        root.path().to_path_buf(),
        storage::Database::at(root.path().join("state.sqlite")),
        cache.clone(),
    ));
    let io = Io::new().unwrap();
    let settings = cx.new(|cx| {
        let mut settings = crate::AppSettings::kept_in(root.path());
        settings.set_local_folders(vec![folder.clone()], cx);
        settings
    });
    let session = cx.new(|cx| Session::new(Vec::new(), local, settings, io.clone(), cx));
    assert!((0..300).any(|_| {
        cx.run_until_parked();
        if session.read_with(cx, |session, _| session.local_client().is_some()) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
        false
    }));
    let library = cx.new(|cx| Library::new(session, io, cache, cx));
    let playlist = ItemId::local("mix");
    let repeated = TrackId::Local(folder.join("repeated.flac"));
    let other = TrackId::Local(folder.join("other.flac"));
    library.update(cx, |library, cx| {
        let held = library.held_mut(Shelf::Local);
        place(
            &mut held.state,
            &mut held.awaited,
            Landed::Playlists(Ok(vec![Playlist {
                id: playlist.clone(),
                track_count: 5,
                ..Playlist::default()
            }])),
            Shelf::Local.fatal(),
        );
        let copies = vec![repeated.clone(), repeated.clone()];
        assert!(library.remove_tracks_from_playlist(playlist.clone(), copies.clone(), cx));
        assert_eq!(library.playlist(&playlist).unwrap().track_count, 3);
        assert!(library.remove_tracks_from_playlist(playlist.clone(), copies, cx));
        assert_eq!(library.playlist(&playlist).unwrap().track_count, 3);

        assert!(library.remove_tracks_from_playlist(
            playlist.clone(),
            vec![repeated.clone(), other.clone()],
            cx,
        ));
        assert_eq!(library.playlist(&playlist).unwrap().track_count, 2);
        assert_eq!(
            library.withheld(&playlist),
            HashSet::from([repeated, other])
        );
        assert_eq!(library.held_rows.len(), 1);
        let hold = library.held_rows[0].id;
        library.take_back_rows(hold, cx);
        assert_eq!(library.playlist(&playlist).unwrap().track_count, 5);
        assert!(library.withheld(&playlist).is_empty());
    });
}
