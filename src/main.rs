use eframe::egui;

fn main() -> eframe::Result {
    // Stopped from outside (Ctrl+C, logging out): lasers off first.
    let stop = || {
        endlaser::lasercube::stop_all();
        std::process::exit(0);
    };
    if let Err(e) = ctrlc::set_handler(stop) {
        eprintln!("Ctrl+C is not handled: {e}");
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("endlaser")
            .with_inner_size([1200.0, 780.0])
            .with_min_inner_size([800.0, 500.0]),
        ..Default::default()
    };
    eframe::run_native("endlaser", options, Box::new(|_cc| Ok(Box::new(endlaser::app::LaserApp::new()))))
}
