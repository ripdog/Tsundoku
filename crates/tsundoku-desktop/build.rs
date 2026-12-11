use cxx_qt_build::{CxxQtBuilder, QmlModule};

fn main() {
    CxxQtBuilder::new_qml_module(
        QmlModule::new("nz.tsundoku.app")
            .qml_file("qml/Main.qml"),
    )
    .qt_module("Network")
    .qt_module("Widgets")
    .qt_module("Quick")
    .include_dir("cpp")
    .cpp_file("cpp/snapshot.cpp")
    .files(["src/bridge.rs"])
    .build();
}
