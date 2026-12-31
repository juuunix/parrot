//! Setup and packaging, run through `./dev`.
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::{env, fs, io};
use parrot_core::download::{fetch, is_good, part_of, Item};
use parrot_core::files::Files;

/// Limit for everything we download, combined
const LIMIT: u64 = 3_000_000_000;

const ITEMS: [(&str, Item); 3] = [
    parrot_core::model::MODEL,
    parrot_core::model::VAD,
    ("tools/yt-dlp", Item {
        url: "https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.12/yt-dlp_macos",
        sha256: "1f5896e8d8f6a29c97ce1b9831923284cbe852d086a52b9d7286065e5bbed619",
        size: 37929376,
    }),
];

const WHISPER_URL: &str = "https://github.com/ggml-org/whisper.cpp.git";
const WHISPER_TAG: &str = "v1.9.6";
const WHISPER_COMMIT: &str = "96ec4d9823e9d0211944172da35f9f29134af990";
/// Estimate used to check the limit before downloading. The real size is about 55 MB
const WHISPER_SIZE: u64 = 60_000_000;

fn size_of(path: &Path) -> io::Result<u64> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        m => m?,
    };
    if !meta.is_dir() { return Ok(meta.len()); }
    let mut sum = 0;
    for entry in fs::read_dir(path)? { sum += size_of(&entry?.path())?; }
    Ok(sum)
}

/// Size of what we downloaded. Audio from videos and build output are not counted.
fn downloaded(root: &Path) -> io::Result<u64> {
    [".dev/data/models", ".dev/data/tools", ".dev/src", ".dev/cargo", "assets/Pretendard.woff2"]
        .iter().map(|p| size_of(&root.join(p))).sum()
}

fn check_limit(used: u64, replaced: u64, more: u64, limit: u64) -> Result<(), String> {
    let total = used.saturating_sub(replaced) + more;
    if total <= limit { return Ok(()); }
    let mb = |n: u64| n / 1_000_000;
    Err(format!("내려받는 것이 한도를 넘어서 멈췄어요. 지금 {}MB, 더 받을 것 {}MB, 한도 {}MB", mb(used), mb(more), mb(limit)))
}

fn git(dir: &Path, args: &[&str]) -> io::Result<String> {
    let out = Command::new("/usr/bin/git").arg("-C").arg(dir).args(args).output()?;
    if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).trim().to_string()) }
    else { Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string())) }
}

/// Checks that the source is at the pinned commit with no changed or added files.
fn source_is_good(dir: &Path) -> bool {
    // Without its own .git, git would look at the outer repository, so check that first
    dir.join(".git").is_dir()
        && git(dir, &["rev-parse", "HEAD"]).is_ok_and(|h| h == WHISPER_COMMIT)
        && git(dir, &["status", "--porcelain", "--ignored"]).is_ok_and(|s| s.is_empty())
}

fn setup(root: &Path) -> Result<(), Box<dyn Error>> {
    // The limit can be lowered to test that setup stops. It cannot be raised
    let limit = env::var("YTS_LIMIT").ok().and_then(|v| v.parse().ok()).unwrap_or(LIMIT).min(LIMIT);
    if env::var_os("YTS_SANDBOX").is_some() { return Err("개발 준비는 시험용 폴더(YTS_SANDBOX)에서 하지 않아요".into()); }
    let files = Files::open()?;
    for (name, item) in &ITEMS {
        let dest = files.data().join(name);
        let state = if is_good(&dest, item)? { "있음" } else {
            check_limit(downloaded(root)?, size_of(&dest)? + size_of(&part_of(&dest))?, item.size, limit)?;
            println!("받는 중: {name} ({}MB)", item.size / 1_000_000);
            fetch(&files, item, &dest)?;
            "받음"
        };
        println!("{state}: {name}");
    }
    files.make_executable(&files.data().join("tools/yt-dlp"))?;

    let source = root.join(".dev/src/whisper.cpp");
    let state = if source_is_good(&source) { "있음" } else {
        check_limit(downloaded(root)?, size_of(&source)?, WHISPER_SIZE, limit)?;
        println!("받는 중: whisper.cpp {WHISPER_TAG}");
        if source.symlink_metadata().is_ok() { files.remove_dir_all(&source)?; }
        let parent = files.create_dir(&root.join(".dev/src"))?;
        git(&parent, &["-c", "advice.detachedHead=false", "clone", "-q", "--depth", "1", "--branch", WHISPER_TAG, WHISPER_URL, "whisper.cpp"])?;
        if !source_is_good(&source) { return Err("받은 whisper.cpp가 정해 둔 커밋과 달라서 쓰지 않아요".into()); }
        "받음"
    };
    println!("{state}: whisper.cpp {WHISPER_TAG}");

    let used = downloaded(root)?;
    check_limit(used, 0, 0, limit)?;
    println!("준비 끝. 내려받은 것 {}MB / 한도 {}MB", used / 1_000_000, limit / 1_000_000);
    Ok(())
}

/// Builds the app bundle in `folder` (`.dev/app/` or `.dev/dist/`). Notifications only work from a bundle.
/// `finished` makes the installed build, which uses the real user folders and includes everything it needs to run without this project.
fn bundle(root: &Path, finished: bool, folder: &str) -> Result<PathBuf, Box<dyn Error>> {
    let files = Files::open()?;
    let (name, id, built) = if finished { ("Parrot", "local.parrot", "release") } else { ("Parrot 시험용", "local.parrot.dev", "debug") };
    let screen = swift_build(root, finished)?;
    let app = root.join(folder).join(format!("{name}.app"));
    if app.symlink_metadata().is_ok() { files.remove_dir_all(&app)?; }
    let bin = files.create_dir(&app.join("Contents/MacOS"))?;
    // The app and `parrot` start the worker that sits next to them
    for program in ["parrot-app", "parrot-worker", "parrot"] {
        let (to, from) = (bin.join(program), if program == "parrot-app" { screen.clone() } else { root.join(".dev/target").join(built).join(program) });
        files.write(&to, &fs::read(from)?)?;
        files.make_executable(&to)?;
        // Swift leaves build paths in the symbols. Strip them from what we give to others
        if finished && program == "parrot-app" { output(Command::new("/usr/bin/strip").args(["-S", "-x"]).arg(&to))?; }
    }
    let resources = files.create_dir(&app.join("Contents/Resources"))?;
    files.write(&resources.join("AppIcon.icns"), &fs::read(root.join("assets/AppIcon.icns"))?)?;
    if finished {
        for (from, to) in [("assets/Pretendard.woff2", "Pretendard.woff2"), ("assets/Pretendard-LICENSE.txt", "Pretendard-LICENSE.txt"), (".dev/src/whisper.cpp/LICENSE", "whisper.cpp-LICENSE.txt")] {
            files.write(&resources.join(to), &fs::read(root.join(from))?)?;
        }
        // The audio downloader. The worker copies it to its data folder on first launch. Only a file with the right hash is included
        let (tool, item) = ITEMS.iter().find(|(p, _)| *p == "tools/yt-dlp").ok_or("부품이 목록에 없어요")?;
        let from = root.join(".dev/data").join(tool);
        if !is_good(&from, item)? { return Err("소리 받는 부품이 정해 둔 것과 달라요. ./dev setup을 먼저 해 주세요".into()); }
        files.write(&resources.join("yt-dlp"), &fs::read(from)?)?;
        files.make_executable(&resources.join("yt-dlp"))?;
    }
    files.write(&app.join("Contents/Info.plist"), INFO.replace("{version}", env!("CARGO_PKG_VERSION")).replace("{name}", name).replace("{id}", id).as_bytes())?;
    let out = Command::new("/usr/bin/codesign").args(["--force", "--deep", "--sign", "-"]).arg(&app).output()?;
    if !out.status.success() { return Err(format!("서명하지 못했어요: {}", String::from_utf8_lossy(&out.stderr)).into()); }
    println!("만들었어요: {}", app.display());
    Ok(app)
}

/// Builds the Swift UI, linked with crates/shell (`libparrot_shell.a`), and returns the path of the program.
/// All build files stay inside `.dev/swift/`.
fn swift_build(root: &Path, finished: bool) -> Result<PathBuf, Box<dyn Error>> {
    let files = Files::open()?;
    let built = if finished { "release" } else { "debug" };
    let work = files.create_dir(&root.join(".dev/swift"))?;
    let mut build = Command::new("/usr/bin/swift");
    build.args(["build", "--disable-sandbox", "-c", built, "--package-path"]).arg(root.join("swift")).arg("--scratch-path").arg(work.join("build"))
        .arg("--cache-path").arg(work.join("cache")).arg("--config-path").arg(work.join("config")).arg("--security-path").arg(work.join("security"))
        .env("PARROT_SHELL_LIB", root.join(".dev/target").join(built)).env("CLANG_MODULE_CACHE_PATH", work.join("modules"));
    if finished {
        build.env("PARROT_INSTALLED", "1");
        // Keep this Mac's user name and folder paths out of what we give to others
        let plain = format!("{}=.", root.display());
        build.args(["-Xswiftc", "-file-prefix-map", "-Xswiftc", &plain, "-Xcc", &format!("-ffile-prefix-map={plain}"), "-Xlinker", "-x"]);
    }
    let out = build.output()?;
    if !out.status.success() { return Err(format!("스위프트 화면을 빌드하지 못했어요:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)).into()); }
    Ok(work.join("build").join(built).join("Parrot"))
}

fn output(command: &mut Command) -> Result<String, Box<dyn Error>> {
    let out = command.output()?;
    if !out.status.success() { return Err(format!("{command:?}: {}", String::from_utf8_lossy(&out.stderr).trim()).into()); }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Checks that the programs run on other Apple silicon Macs: the minimum macOS matches Info.plist, and they only depend on what macOS ships.
fn check_portable(app: &Path) -> Result<(), Box<dyn Error>> {
    let least = env!("MACOSX_DEPLOYMENT_TARGET");
    if !INFO.contains(&format!("<key>LSMinimumSystemVersion</key><string>{least}</string>")) { return Err("Info.plist의 가장 낮은 macOS가 빌드한 값과 달라요".into()); }
    for program in ["parrot-app", "parrot-worker", "parrot"] {
        let path = app.join("Contents/MacOS").join(program);
        let build = output(Command::new("/usr/bin/vtool").arg("-show-build").arg(&path))?;
        if !build.lines().any(|l| l.split_whitespace().collect::<Vec<_>>() == ["minos", least]) { return Err(format!("{program}이 받는 가장 낮은 macOS가 {least}가 아니에요").into()); }
        if output(Command::new("/usr/bin/lipo").arg("-archs").arg(&path))?.trim() != "arm64" { return Err(format!("{program}이 애플 실리콘용이 아니에요").into()); }
        let needs = output(Command::new("/usr/bin/otool").arg("-L").arg(&path))?;
        if let Some(other) = needs.lines().skip(1).map(str::trim).find(|l| !l.starts_with("/usr/lib/") && !l.starts_with("/System/Library/")) { return Err(format!("{program}이 맥에 없는 것에 기대요: {other}").into()); }
    }
    output(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(app))?;
    Ok(())
}

/// Checks that no local paths or test code are left in the app we give to others.
fn check_clean(root: &Path, app: &Path) -> Result<(), Box<dyn Error>> {
    let home = env::var("HOME")?;
    let root = root.display().to_string();
    // The later entries only appear in dev builds. Finding one means test code was included
    let never = [home.as_str(), &root, "/Users/", "--try", "YTS_", "TryApplication", "창의 상태를 바꾸지 못했어요", "칠해지지 않은 자리", "브라우저에서 열기: "];
    for file in ["MacOS/parrot-app", "MacOS/parrot-worker", "MacOS/parrot", "Info.plist"] {
        let bytes = fs::read(app.join("Contents").join(file))?;
        if let Some(found) = never.iter().find(|n| has(&bytes, n)) { return Err(format!("{file}에 남으면 안 되는 글자가 있어요: {found}").into()); }
    }
    Ok(())
}

fn has(bytes: &[u8], text: &str) -> bool { bytes.windows(text.len()).any(|w| w == text.as_bytes()) }

/// Makes the disk image to install from. Opening it shows the app next to the Applications folder, ready to drag over.
/// Built separately in `.dev/dist/`, so `.dev/app/Parrot.app` is left alone.
fn dist(root: &Path) -> Result<(), Box<dyn Error>> {
    let files = Files::open()?;
    let out = files.create_dir(&root.join(".dev/dist"))?;
    let (stage, opened) = (out.join("stage"), out.join("opened"));
    for old in [&stage, &opened] { if old.symlink_metadata().is_ok() { files.remove_dir_all(old)?; } }
    let app = bundle(root, true, ".dev/dist/stage")?;
    check_portable(&app)?;
    check_clean(root, &app)?;
    // Extended attributes such as where a file came from would break the signature on the other Mac
    output(Command::new("/usr/bin/xattr").args(["-cr"]).arg(&app))?;
    output(Command::new("/bin/ln").args(["-s", "/Applications"]).arg(stage.join("Applications")))?;
    let look = files.create_dir(&stage.join(".background"))?;
    files.write(&look.join("background.tiff"), &fs::read(root.join("assets/dmg/background.tiff"))?)?;
    files.write(&stage.join(".DS_Store"), &fs::read(root.join("assets/dmg/DS_Store"))?)?;
    let packed = out.join(format!("Parrot-{}.dmg", env!("CARGO_PKG_VERSION")));
    if packed.symlink_metadata().is_ok() { files.remove_file(&packed)?; }
    // The background is found by volume name, so the name must match assets/make-dmg-layout.swift.
    // `hdiutil create -srcfolder` would mount the image in /Volumes, which the guard blocks. Fill an empty image mounted in `.dev/` instead
    let plain = out.join("plain.dmg");
    if plain.symlink_metadata().is_ok() { files.remove_file(&plain)?; }
    let size = format!("{}m", size_of(&stage)? / 1_000_000 + 20);
    output(Command::new(HDIUTIL).args(["create", "-quiet", "-volname", "Parrot", "-fs", "HFS+", "-layout", "NONE", "-size", &size]).arg(&plain))?;
    files.create_dir(&opened)?;
    mounted(&plain, &opened, &[], || output(Command::new("/usr/bin/ditto").args(["--norsrc", "--noextattr"]).arg(&stage).arg(&opened)).map(|_| ()))?;
    output(Command::new(HDIUTIL).args(["convert", "-quiet", "-format", "ULFO", "-o"]).arg(&packed).arg(&plain))?;
    files.remove_file(&plain)?;
    // Open it as the other Mac would, and check the app inside
    mounted(&packed, &opened, &["-readonly"], || check_portable(&opened.join("Parrot.app")))?;
    for done in [&stage, &opened] { files.remove_dir_all(done)?; }
    println!("만들었어요: {} ({}MB)", packed.display(), size_of(&packed)? / 1_000_000);
    println!("다른 맥에서 여는 방법은 README에 있어요.");
    Ok(())
}

const HDIUTIL: &str = "/usr/bin/hdiutil";

/// Runs `act` while `image` is mounted at `place`. Unmounts it even if `act` fails.
fn mounted(image: &Path, place: &Path, options: &[&str], act: impl FnOnce() -> Result<(), Box<dyn Error>>) -> Result<(), Box<dyn Error>> {
    output(Command::new(HDIUTIL).args(["attach", "-quiet", "-nobrowse", "-mountpoint"]).arg(place).args(options).arg(image))?;
    let done = act();
    output(Command::new(HDIUTIL).args(["detach", "-quiet"]).arg(place))?;
    done
}

const INFO: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundleName</key><string>{name}</string>
<key>CFBundleExecutable</key><string>parrot-app</string>
<key>CFBundleIconFile</key><string>AppIcon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>{version}</string>
<key>CFBundleVersion</key><string>{version}</string>
<key>CFBundleDevelopmentRegion</key><string>ko</string>
<key>LSMinimumSystemVersion</key><string>15.4</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
"#;

/// Creates the skill in a test project folder only, never in the real `~/.claude`.
fn skill(root: &Path) -> Result<(), Box<dyn Error>> {
    let files = Files::open()?;
    let project = root.join(".dev/tool-test");
    let dir = files.create_dir(&project.join(".claude/skills").join(parrot_core::skill::NAME))?;
    files.write(&dir.join("SKILL.md"), parrot_core::skill::text(&root.join(".dev/target/debug/parrot"), &files.library()).as_bytes())?;
    println!("만들었어요. 이 폴더에서 claude를 열고 유튜브 링크를 주면 돼요: {}", project.display());
    Ok(())
}

/// Tries to write outside `.dev/` on purpose. Fails if that is not blocked.
fn try_outside() -> Result<(), Box<dyn Error>> {
    let files = Files::open()?;
    let home = PathBuf::from(env::var_os("HOME").ok_or("홈 폴더를 알 수 없어요")?);
    let name = "Parrot 시험.txt";
    for path in [home.join(name), files.data().join("../..").join(name)] {
        match files.write(&path, b"") {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && path.symlink_metadata().is_err() => println!("막음: {e}"),
            _ => return Err(format!("막지 못했어요: {}", path.display()).into()),
        }
    }
    Ok(())
}

fn run(what: Option<&str>) -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").canonicalize()?;
    match what {
        Some("setup") => setup(&root),
        Some("bundle") => bundle(&root, false, ".dev/app").map(|_| ()),
        Some("release") => {
            let app = bundle(&root, true, ".dev/app")?;
            check_portable(&app)?;
            check_clean(&root, &app)?;
            println!("이 앱을 응용 프로그램 폴더로 옮긴 다음 열어 주세요.");
            Ok(())
        }
        Some("dist") => dist(&root),
        Some("skill") => skill(&root),
        Some("try-outside") => try_outside(),
        _ => Err("쓰는 법: ./dev setup, ./dev app, ./dev release, ./dev dist, ./dev skill, ./dev try-outside".into()),
    }
}

fn main() -> ExitCode {
    match run(env::args().nth(1).as_deref()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => { eprintln!("{e}"); ExitCode::FAILURE }
    }
}
