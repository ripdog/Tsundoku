use cxx_qt_build::{CxxQtBuilder, QmlModule};

fn main() {
    let module = QmlModule::new("nz.tsundoku.app").qml_files([
        "qml/Main.qml",
        "qml/HomePage.qml",
        "qml/LibraryPage.qml",
        "qml/NovelPage.qml",
        "qml/ReaderPage.qml",
        "qml/AutoScroller.qml",
        "qml/LineWheelHandler.qml",
        "qml/DictionaryHover.qml",
        "qml/DictionaryPopup.qml",
        "qml/NamesDialog.qml",
        "qml/NovelMenu.qml",
        "qml/JobsPage.qml",
        "qml/NameReviewPage.qml",
        "qml/AddJobDialog.qml",
        "qml/SettingsPage.qml",
        "qml/SyncPage.qml",
        "qml/LibraryMissingPage.qml",
    ]);
    CxxQtBuilder::new_qml_module(module)
        .qt_module("Network")
        .qt_module("Widgets")
        .qt_module("Quick")
        .include_dir("cpp")
        .cpp_file("cpp/snapshot.cpp")
        .cpp_file("cpp/clipboard.cpp")
        .files(["src/bridge.rs"])
        .build();
}
