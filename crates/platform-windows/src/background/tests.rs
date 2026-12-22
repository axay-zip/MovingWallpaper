use super::*;

fn plain() -> Signs {
    Signs {
        status: 1,
        background_type: Some(0),
        desktop_spotlight: Some(0),
        pictures: vec![r"C:\Pictures\lake.jpg".into()],
    }
}

#[test]
fn pictures_and_colours_are_accepted() {
    assert_eq!(judge(&plain()), Ok(()));
    let colour = Signs {
        background_type: Some(1),
        pictures: vec![],
        // Windows 10 has no Spotlight for the desktop, and no such value.
        desktop_spotlight: None,
        ..plain()
    };
    assert_eq!(judge(&colour), Ok(()));
}

#[test]
fn a_slideshow_is_recognised() {
    // Also while a remote session has paused it.
    for status in [2, 3, 2 | 4, 7] {
        let signs = Signs { status, ..plain() };
        assert_eq!(judge(&signs), Err(StillError::Slideshow), "{status}");
    }
    let signs = Signs {
        background_type: Some(2),
        ..plain()
    };
    assert_eq!(judge(&signs), Err(StillError::Slideshow));
}

#[test]
fn every_single_sign_of_spotlight_is_enough() {
    let newer =
        r"C:\x\Packages\MicrosoftWindows.Client.CBS_1\LocalCache\Microsoft\irisservice\1\a.jpg";
    let older = r"C:\x\Packages\Microsoft.Windows.ContentDeliveryManager_1\LocalState\Assets\a";
    for signs in [
        Signs {
            background_type: Some(3),
            ..plain()
        },
        Signs {
            desktop_spotlight: Some(1),
            ..plain()
        },
        Signs {
            pictures: vec![r"C:\a.jpg".into(), newer.into()],
            ..plain()
        },
        Signs {
            pictures: vec![older.into()],
            ..plain()
        },
    ] {
        assert_eq!(judge(&signs), Err(StillError::Spotlight));
    }
}

#[test]
fn a_strange_background_type_is_refused() {
    for background_type in [Some(4), Some(99)] {
        let signs = Signs {
            background_type,
            ..plain()
        };
        assert_eq!(judge(&signs), Err(StillError::Spotlight));
    }
}

/// New Windows accounts may not have the value yet.
#[test]
fn a_missing_background_type_needs_no_other_sign() {
    let missing = || Signs {
        background_type: None,
        ..plain()
    };
    assert_eq!(judge(&missing()), Ok(()));
    let slideshow = Signs {
        status: 3,
        ..missing()
    };
    assert_eq!(judge(&slideshow), Err(StillError::Slideshow));
    let switched_on = Signs {
        desktop_spotlight: Some(1),
        ..missing()
    };
    assert_eq!(judge(&switched_on), Err(StillError::Spotlight));
    let downloaded = Signs {
        pictures: vec![r"C:\x\LocalCache\Microsoft\IrisService\1\a.jpg".into()],
        ..missing()
    };
    assert_eq!(judge(&downloaded), Err(StillError::Spotlight));
}

#[test]
fn virtual_desktops_are_counted_by_their_ids() {
    // As in the registry: the first three parts have their bytes reversed.
    let ids: Vec<u8> = (0..32).collect();
    let names = desktop_names(Some(&ids), true).unwrap();
    assert_eq!(names.len(), 2);
    assert_eq!(
        names[0].to_lowercase(),
        "{03020100-0504-0706-0809-0a0b0c0d0e0f}"
    );
    // Virtual desktops have never been used.
    assert_eq!(desktop_names(None, false).map(|n| n.len()), Some(1));
}

#[test]
fn a_list_of_desktops_without_sense_is_not_trusted() {
    assert_eq!(desktop_names(None, true), None);
    assert_eq!(desktop_names(Some(&[]), false), None);
    assert_eq!(desktop_names(Some(&[0; 17]), false), None);
}

/// Only reads. Never prints what it finds: the path is the person's own.
#[test]
fn the_real_background_can_be_read() {
    crate::enable_dpi_awareness().unwrap();
    match WindowsBackend.read() {
        Ok(Reading { now, .. }) => {
            for display in crate::displays().unwrap() {
                // Without a monitor path, as in some remote sessions, stills
                // are refused.
                let known =
                    now.per_display.contains_key(&display.id) || !display.id.starts_with(r"\\?\");
                assert!(known, "a display has another id for backgrounds");
            }
            assert!((0..=5).contains(&now.position));
            assert!(now.colour <= 0xFF_FFFF);
        }
        Err(e) => panic!("{e:?}"),
    }
}

/// Only reads, and prints nothing of it.
#[test]
fn the_real_virtual_desktops_can_be_counted() {
    let desktops = WindowsBackend.desktops().expect("a list that makes sense");
    assert!(!desktops.is_empty());
}
