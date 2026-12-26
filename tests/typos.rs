//! Queries with typing mistakes, and what is searched for instead.
use biteverything::{
    index::{Directory, Kind, Snapshot},
    search::{Query, Results},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

fn data(folders: &[(&str, &[&str])]) -> Arc<Snapshot> {
    let dirs = folders.iter().map(|(path, names)| {
        // As the system writes it, which the index does.
        let path = path.replace('/', std::path::MAIN_SEPARATOR_STR);
        let mut dir = Directory::new(Arc::from(Path::new(&path)));
        for name in *names {
            dir.push(name, !name.contains('.'), 10, 1_700_000_000);
        }
        dir
    });
    Arc::new(Snapshot::from_dirs(dirs.collect()))
}

fn q(text: &str) -> Query {
    Query {
        text: text.into(),
        ..Query::default()
    }
}

fn found(query: &Query, data: &Arc<Snapshot>) -> Option<Results> {
    let first = query.search(data.clone(), || false).unwrap();
    assert_eq!(first.total, 0, "{}", query.text);
    query.meant(data.clone(), || false)
}

// What is searched for instead of the text, over these files.
fn instead(text: &str, names: &[&str]) -> Option<String> {
    let data = data(&[("/a", names)]);
    found(&q(text), &data)?.corrected.map(|c| c.shown)
}

#[test]
fn a_mistyped_word_finds_what_was_meant_and_says_so() {
    let data = data(&[("/a", &["Invoice 7.pdf", "invoice.txt", "notes.txt"])]);
    for typo in [
        "invocie", "invoce", "invoicee", "invoixe", "imvoice", "Invocie ",
    ] {
        let found = found(&q(typo), &data).unwrap();
        let corrected = found.corrected.clone().unwrap();
        assert_eq!((found.total, found.loose), (2, true), "{typo}");
        assert_eq!(corrected.typed, typo.trim());
        assert_eq!(corrected.shown, "invoice");
        assert_eq!(found.basis().corrected, Some(corrected));
    }
    // One mistake too many, and nothing like it.
    for text in ["incvoie", "zebra"] {
        assert!(found(&q(text), &data).is_none(), "{text}");
    }
}

#[test]
fn only_the_wrong_words_are_changed() {
    let names = [
        "Annual Report 2026.txt",
        "Manual.pdf",
        "Annual Budget.pdf",
        "Annual report.pdf",
    ];
    for (text, want) in [
        ("anual reprot 2026", Some("annual report 2026")),
        ("Annual reprot 2026", Some("Annual report 2026")),
        ("annual  reprot.pdf", Some("annual  report.pdf")),
        ("reprot2026", None),
        ("annual_reprot", None),
        // Both are words of names, so neither is wrong.
        ("manual budget", None),
    ] {
        assert_eq!(instead(text, &names).as_deref(), want, "{text}");
    }
    let names = ["annual_report2026.pdf"];
    let want = Some("report2026".to_owned());
    assert_eq!(instead("reprot2026", &names), want);
    let want = Some("annual_report".to_owned());
    assert_eq!(instead("anual_reprot", &names), want);
}

#[test]
fn what_is_not_a_plain_word_stays_as_typed() {
    let names = ["invoice.pdf", "invoice old.txt", "readme.md"];
    for (text, want) in [
        ("invocie ext:pdf", Some("invoice ext:pdf")),
        ("size:<1mb invocie", Some("size:<1mb invoice")),
        ("file:invocie", Some("file:invoice")),
        ("invocie -old", Some("invoice -old")),
        ("invocie !readme", Some("invoice !readme")),
        ("invocie regex:pdf$", Some("invoice regex:pdf$")),
        ("invocie *.txt", Some("invoice *.txt")),
        ("invocie ext:md", None),
        ("folder:invocie", None),
        ("\"invocie\"", None),
        ("in\"vocie\"", None),
        ("invocie*", None),
        ("regex:invocie", None),
        // No folder there is like it.
        ("path:invocie", None),
        ("content:invocie", None),
        ("invocie content:pdf", None),
        ("a/invocie", Some("a/invoice")),
        ("invocie|raedme", None),
        ("invocie:pdf", None),
        ("!invoice !readme !raedme", None),
    ] {
        assert_eq!(instead(text, &names).as_deref(), want, "{text}");
    }
}

#[test]
fn the_kind_and_place_chosen_at_the_side_hold() {
    let data = data(&[
        ("/a", &["Invoices", "invoice.pdf"]),
        ("/b", &["invoke.png"]),
    ]);
    let ask = |kind, scope: Option<&str>| {
        let query = Query {
            kind,
            scope: scope.map(PathBuf::from),
            ..q("invoie")
        };
        Some(found(&query, &data)?.corrected.unwrap().shown)
    };
    assert_eq!(ask(None, None).unwrap(), "invoice");
    assert_eq!(ask(Some(Kind::Image), None).unwrap(), "invoke");
    assert_eq!(ask(None, Some("/b")).unwrap(), "invoke");
    assert_eq!(ask(Some(Kind::Video), None), None);
    // A word some name has is right, wherever that name is.
    let query = Query {
        scope: Some("/b".into()),
        ..q("invoice")
    };
    assert!(found(&query, &data).is_none());
    // Another program is told nothing of names outside its folders.
    let query = Query {
        within: vec!["/b".into()],
        ..q("invocie")
    };
    assert!(found(&query, &data).is_none());
}

#[test]
fn letters_are_compared_as_the_index_folds_them() {
    for (text, name, want) in [
        ("resmué", "Résumé 3.pdf", "résumé"),
        (
            "re\u{301}smue\u{301}",
            "Re\u{301}sume\u{301} 3.pdf",
            "résumé",
        ),
        ("Strasße", "Straße.txt", "straße"),
        ("Договро", "договор.docx", "договор"),
        ("τιμολόγοι", "Τιμολόγιο.pdf", "τιμολόγιο"),
    ] {
        assert_eq!(instead(text, &[name]).as_deref(), Some(want), "{text}");
    }
    // Only that word, and what it finds is the same without its accents.
    let both = data(&[("/a", &["Universität Übersicht.txt", "universitat.txt"])]);
    let found = found(&q("univeristat ubersicht"), &both).unwrap();
    assert_eq!(found.corrected.unwrap().shown, "universität ubersicht");
    let again = q("univeristat").search_as("universität", both, || false);
    assert_eq!(again.unwrap().total, 2);
    // One other sign is another word: a yearly report, not a quarterly one.
    assert_eq!(instead("季度报告", &["年度报告.pdf"]), None);
}

#[test]
fn numbers_and_short_words_are_left_alone() {
    for (text, name) in [
        ("2062", "2026.pdf"),
        ("20261", "2026.pdf"),
        ("report 2062", "report 2026.pdf"),
        ("img_2041", "img_2014.jpg"),
        ("tax", "tan.txt"),
        // The first letter, or another one changed in a word of four.
        ("dask", "task.txt"),
        ("tesk", "task.txt"),
        // Two mistakes in a word that is not long, or one of them first.
        ("docmunets", "documents.txt"),
        ("zpreadshete", "spreadsheet.ods"),
    ] {
        assert_eq!(instead(text, &[name]), None, "{text}");
    }
    assert_eq!(instead("taks", &["task.txt"]).unwrap(), "task");
    let two = instead("spraedshete", &["spreadsheet.ods"]);
    assert_eq!(two.unwrap(), "spreadsheet");
}

#[test]
fn the_nearest_then_the_most_common_word_is_taken() {
    // Fewer mistakes come before how common a word is.
    let names = ["presentation.odp", "presentations 1", "presentations 2"];
    assert_eq!(instead("presentatino", &names).unwrap(), "presentation");
    // Then the first letter.
    let names = ["hater 1", "hater 2", "water.txt"];
    assert_eq!(instead("waterr", &names).unwrap(), "water");
    assert_eq!(
        instead("wster", &["easter 1", "easter 2", "wester"]).unwrap(),
        "wester"
    );
    // Then how many names have it, then the alphabet.
    let names = ["planet 1", "planed 1", "planed 2"];
    assert_eq!(instead("planek", &names).unwrap(), "planed");
    let names = ["planet 1", "planed 1"];
    assert_eq!(instead("planek", &names).unwrap(), "planed");
    // The best that has what else is asked for, not the best of all.
    let names = ["planed 1.txt", "planed 2.txt", "planet.pdf"];
    let want = "planet ext:pdf";
    assert_eq!(instead("planek ext:pdf", &names).unwrap(), want);
}

#[test]
fn the_same_word_is_taken_however_the_work_is_shared() {
    let mut dirs = vec![];
    for i in 0..4000 {
        let mut dir = Directory::new(Arc::from(PathBuf::from(format!("/a/{i:04}"))));
        // As common as each other, so that the alphabet decides.
        dir.push(["planet.txt", "planed.txt"][i % 2], false, 1, 1);
        dir.push(&format!("{i}.txt"), false, 1, 1);
        dirs.push(dir);
    }
    let data = Arc::new(Snapshot::from_dirs(dirs));
    for _ in 0..20 {
        let found = found(&q("planek"), &data).unwrap();
        assert_eq!(found.corrected.unwrap().shown, "planed");
        assert_eq!(found.total, 2000);
    }
}

#[test]
fn looking_for_a_word_ends_when_it_is_not_wanted_any_more() {
    let mut dir = Directory::new(Arc::from(Path::new("/a")));
    for i in 0..100_000 {
        dir.push(&format!("invoice {i}.txt"), false, 1, 1);
    }
    let data = Arc::new(Snapshot::from_dirs(vec![dir]));
    let query = q("invocie");
    assert!(query.corrected(data.clone(), || true).is_none());
    // In the middle of a folder as well.
    let asked = AtomicUsize::new(0);
    let late = || asked.fetch_add(1, Ordering::Relaxed) >= 5;
    assert!(query.corrected(data.clone(), late).is_none());
    assert!(asked.into_inner() < 20);
    assert!(query.corrected(data, || false).is_some());
}

#[test]
fn chance_starts_of_words_do_not_hide_what_a_mistyped_word_meant() {
    let chance = "stripIgnoredCharacters.js";
    let shown = |names: &[&str]| {
        let found = found(&q("strign"), &data(&[("/a", names)])).unwrap();
        let shown = found.corrected.as_ref().map(|c| c.shown.clone());
        (shown, found.total, found.loose)
    };
    let string = Some("string".to_owned());
    let names = [chance, "string.h", "strings.txt", "to_string.c"];
    assert_eq!(shown(&names), (string.clone(), 3, true));
    // As many of each, of which it is the whole word that is meant.
    assert_eq!(shown(&names[..2]), (string, 1, true));
    // More that it does begin the words of.
    let names = [chance, "stripIgnoredCharacters.ts", "string.h"];
    assert_eq!(shown(&names), (None, 2, true));
    assert_eq!(shown(&[chance]), (None, 1, true));
    // What several words find in the folder's path was not mistyped.
    let data = data(&[("/Strign", &["readme.md"]), ("/b", &["string readme"])]);
    let found = found(&q("strign readme"), &data).unwrap();
    assert_eq!((found.corrected, found.total), (None, 1));
}

#[test]
fn the_plural_and_words_told_by_capitals_have_the_word_as_well() {
    let both = ["Invoices 2024.pdf", "My invoices.docx"];
    let capitals = ["MyInvoiceList.pdf"];
    for typo in ["invocie", "invoce", "imvoice", "invoicr"] {
        assert_eq!(instead(typo, &both).unwrap(), "invoice", "{typo}");
        assert_eq!(instead(typo, &capitals).unwrap(), "invoice", "{typo}");
    }
    assert_eq!(instead("invocies", &both).unwrap(), "invoices");
    assert_eq!(
        instead("invocielist", &["InvoiceList.pdf"]).unwrap(),
        "invoicelist"
    );
    assert_eq!(instead("taks", &["Tasks.ods"]).unwrap(), "tasks");
    assert_eq!(instead("resmué", &["Résumés.pdf"]).unwrap(), "résumé");
    // Nothing tells where a word ends in these.
    for (text, name) in [("swiftly", "swiftgyb"), ("tasl", "tas"), ("tsa", "tas")] {
        assert_eq!(instead(text, &[name]), None, "{text}");
    }
    // One that is there as it is comes first, however many have the plural.
    let names = ["waders 1", "waders 2", "water"];
    assert_eq!(instead("waier", &names).unwrap(), "water");
}

#[test]
fn a_word_is_taken_that_all_else_in_the_query_fits() {
    let mut names = vec!["planet.pdf".to_owned(), "planet report.txt".to_owned()];
    for end in ["a", "b", "c", "d", "e", "f", "g", "h", "i"] {
        for i in 0..3 {
            names.push(format!("plane{end} {i}.txt"));
        }
    }
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let others = [("/b", &names[2..]), ("/a", &names[..2])];
    let data = data(&others);
    for (text, want) in [
        ("planek ext:pdf", "planet ext:pdf"),
        ("planek regex:pdf$", "planet regex:pdf$"),
        ("path:/a planek", "path:/a planet"),
        ("planek -txt", "planet -txt"),
        ("planek reprot", "planet report"),
        ("planek report", "planet report"),
    ] {
        let found = found(&q(text), &data).unwrap();
        assert_eq!(found.corrected.unwrap().shown, want);
    }
}

#[test]
fn a_pasted_text_is_not_compared_with_every_name() {
    let data = data(&[("/a", &["invoice.txt"])]);
    let asked = AtomicUsize::new(0);
    let ask = || {
        asked.fetch_add(1, Ordering::Relaxed);
        false
    };
    let query = q(&"many words that were pasted ".repeat(20));
    assert!(query.corrected(data, ask).is_none());
    assert_eq!(asked.into_inner(), 0);
}

#[test]
fn a_mistyped_folder_finds_it_and_what_is_in_it() {
    let data = data(&[
        ("/home", &["Atlas", "Summer Trips", "TaxReports"]),
        ("/home/Atlas", &["readme.md", "Drafts"]),
        ("/home/Atlas/Drafts", &["plan 2025.odt", "plan 2026.odt"]),
        ("/home/Summer Trips", &["map.png"]),
        ("/home/TaxReports", &["2026.pdf"]),
    ]);
    for (text, want, total) in [
        // The folder itself, by its name.
        ("atals", "atlas", 1),
        ("folder:atals", "folder:atlas", 1),
        // One word in the path and one in the name, either or both wrong.
        ("atals readme", "atlas readme", 1),
        ("atlas raedme", "atlas readme", 1),
        ("atals raedme", "atlas readme", 1),
        ("raedme atals", "readme atlas", 1),
        ("atals plan 2026", "atlas plan 2026", 1),
        ("atals ext:odt plan", "atlas ext:odt plan", 2),
        ("atals plan -2026", "atlas plan -2026", 1),
        ("reprots 2026", "reports 2026", 1),
        ("atals home", "atlas home", 1),
        // Filters by path.
        ("path:atals", "path:atlas", 4),
        ("path:atals plan", "path:atlas plan", 2),
        ("path:atals ext:md", "path:atlas ext:md", 1),
        ("path:atlas/drfats", "path:atlas/drafts", 2),
        ("folder:path:atals", "folder:path:atlas", 1),
        // Paths.
        ("atals/", "atlas/", 5),
        ("atals/readme", "atlas/readme", 1),
        ("atlas/raedme", "atlas/readme", 1),
        ("/home/atals/drfats/plan", "/home/atlas/drafts/plan", 2),
        ("atals/drafts/", "atlas/drafts/", 3),
        ("atals/*.md", "atlas/*.md", 1),
        ("atals/ plan", "atlas/ plan", 2),
        ("summer tirps/map", "summer trips/map", 1),
        ("file:atals/readme", "file:atlas/readme", 1),
    ] {
        let found = found(&q(text), &data).unwrap_or_else(|| panic!("{text}"));
        assert!(found.loose, "{text}");
        let corrected = found.corrected.unwrap();
        assert_eq!((&*corrected.typed, &*corrected.shown), (text, want));
        assert_eq!(found.total, total, "{text}");
    }
    for text in [
        // Nothing there has the rest.
        "atals zebra",
        "atals/map",
        "path:atals map",
        "path:atals ext:pdf",
        "raedme/atlas",
        // A file is no folder.
        "raedme/",
        // As typed.
        "path:\"atals\"",
        "\"atals\" readme",
        "path:atals|path:drfats",
        "path:atals content:plan",
        "readme -path:/home !path:atals",
        "path:hoem2026",
    ] {
        assert!(found(&q(text), &data).is_none(), "{text}");
    }
}

#[test]
fn a_right_word_in_a_path_is_not_changed() {
    let data = data(&[
        ("/planet", &["report.txt", "planed.txt"]),
        ("/planer", &["old.txt"]),
        ("/planer/old", &["x.txt"]),
    ]);
    // Of a location itself no name tells.
    for text in ["path:planet old", "planet/old", "planet planed old"] {
        assert!(found(&q(text), &data).is_none(), "{text}");
    }
    let found = found(&q("planer reprot"), &data);
    assert!(found.is_none());
}

#[test]
fn names_come_before_folders_and_fewer_mistakes_before_that() {
    let shown = |text: &str, data| found(&q(text), &data).unwrap().corrected.unwrap().shown;
    let both = data(&[
        ("/planes", &["report 1", "report 2", "report 3"]),
        ("/b", &["planet report"]),
    ]);
    assert_eq!(shown("planek report", both), "planet report");
    let near = data(&[
        ("/presentation", &["report 1"]),
        ("/b", &["presentations report"]),
    ]);
    assert_eq!(shown("presentatino report", near), "presentation report");
}

#[test]
fn a_folder_put_right_keeps_to_the_place_and_kind() {
    let data = data(&[
        ("/a/Invoices", &["report.pdf", "report.png"]),
        ("/a/Invoices/old", &["report.pdf"]),
        ("/b/invoicer", &["report.pdf"]),
    ]);
    let ask = |text: &str, kind, scope: &str| {
        let query = Query {
            kind,
            scope: Some(scope.into()),
            ..q(text)
        };
        let found = found(&query, &data)?;
        Some((found.corrected.unwrap().shown, found.total))
    };
    let some = |text: &str, total| Some((text.to_owned(), total));
    assert_eq!(
        ask("invocies report", None, "/a"),
        some("invoices report", 3)
    );
    // The place is in such a folder itself.
    let place = "/a/Invoices/old";
    assert_eq!(ask("path:invocies", None, place), some("path:invoices", 1));
    assert_eq!(
        ask("invocies report", None, place),
        some("invoices report", 1)
    );
    let image = Some(Kind::Image);
    assert_eq!(ask("path:invocies", image, "/a"), some("path:invoices", 1));
    assert_eq!(ask("path:invocies", image, "/b"), None);
    // Another program is told nothing of folders outside its own.
    let query = Query {
        within: vec!["/b".into()],
        ..q("path:invocies")
    };
    assert!(found(&query, &data).is_none());
}

#[test]
fn folders_are_compared_as_the_index_folds_them() {
    let data = data(&[
        ("/a/Résumés", &["brief.pdf"]),
        ("/a/Договор", &["copy.pdf"]),
        ("/a/MyInvoiceList", &["seven.pdf"]),
    ]);
    for (text, want) in [
        ("resmué brief", "résumé brief"),
        ("path:resmués", "path:résumés"),
        ("договро/copy", "договор/copy"),
        ("invocie seven", "invoice seven"),
    ] {
        let found = found(&q(text), &data).unwrap();
        assert_eq!(found.corrected.unwrap().shown, want, "{text}");
    }
}

#[test]
fn many_words_leave_a_path_as_typed() {
    let name = "one1 alpha bravo charlie delta echoes foxtrot hotel india juliet kilos limas mikes";
    let data = data(&[("/home/atlas", &[name])]);
    let words = name.replace("alpha", "alhpa");
    let shown = |text: &str| Some(found(&q(text), &data)?.corrected.unwrap().shown);
    assert_eq!(
        shown(&format!("path:atlas {words}")),
        Some(format!("path:atlas {name}"))
    );
    assert_eq!(shown(&format!("path:atals {words}")), None);
    let long = "/a".repeat(1000);
    assert_eq!(shown(&format!("{long}/atals")), None);
    // Also short ones, as numbers are, each of which a path may have. Names
    // alone are quick to compare with many.
    let numbers = |n: usize| (0..n).map(|i| format!("{} ", i % 10)).collect::<String>();
    let name = format!("{} report.txt", numbers(10));
    let data = crate::data(&[("/home/atlas", &[&name])]);
    let shown = |text: &str| Some(found(&q(text), &data)?.corrected.unwrap().shown);
    let (few, many) = (numbers(60), numbers(2000));
    assert_eq!(
        shown(&format!("{few}path:atals")),
        Some(format!("{few}path:atlas"))
    );
    assert_eq!(shown(&format!("{many}path:atals")), None);
    assert_eq!(
        shown(&format!("{many}path:atlas reprot")),
        Some(format!("{many}path:atlas report"))
    );
}

// What is told instead finds something, whatever is typed, and is the same
// however the folders lie in the index.
#[test]
fn whatever_is_shown_instead_finds_something() {
    let folders = [
        "Atlas",
        "atlas maps",
        "Drafts",
        "Rapport",
        "Résumé",
        "a",
        "2026",
    ];
    let mut dirs = vec![("/".to_owned(), vec!["Atlas", "home"])];
    for a in folders {
        for b in folders {
            dirs.push((
                format!("/home/{a}/{b}"),
                vec!["plan.odt", "map 1.png", "Atlas"],
            ));
        }
    }
    let dirs: Vec<(&str, &[&str])> = dirs.iter().map(|(p, n)| (&**p, &**n)).collect();
    let data = data(&dirs);
    let words = [
        "atals", "drfats", "rappor", "resmué", "map", "plna", "2026", "atlas",
    ];
    let mut changed = 0;
    for a in words {
        for b in words {
            for text in [
                format!("{a} {b}"),
                format!("{a}/{b}"),
                format!("/{a}/{b}/"),
                format!("path:{a} {b}"),
                format!("path:{a}/{b} plan"),
                format!("{a}/ {b}"),
                format!("//{a}//{b}"),
                format!("path:/ {a}/*{b}"),
            ] {
                let query = q(&text);
                if query.search(data.clone(), || false).unwrap().total > 0 {
                    continue;
                }
                let Some(found) = query.corrected(data.clone(), || false) else {
                    continue;
                };
                changed += 1;
                assert!(found.total > 0 && found.total == found.hits.len(), "{text}");
                let shown = found.corrected.unwrap().shown;
                let again = query.search_as(&shown, data.clone(), || false).unwrap();
                assert_eq!(again.total, found.total, "{text}: {shown}");
            }
        }
    }
    assert!(changed > 100, "{changed}");
}
