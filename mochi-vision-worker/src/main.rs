use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use mochi_vision_worker::{AnimalModels, OnnxEmbedder, serve, serve_animals};

enum Mode {
    Scene(PathBuf),
    Animals {
        detector: PathBuf,
        classifier: PathBuf,
        names: PathBuf,
        vectors: PathBuf,
    },
}

struct Arguments {
    runtime: PathBuf,
    threads: usize,
    mode: Mode,
}

fn main() -> ExitCode {
    let Some(args) = arguments(std::env::args_os().skip(1)) else {
        eprintln!(
            "usage: mochi-vision-worker --runtime <library> (--model <model.onnx> | --detector <detector.onnx> --classifier <bioclip2-image.onnx> --species-names <species-v1.json> --species-vectors <species-v1.f16>) --threads <n>"
        );
        return ExitCode::from(2);
    };
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let result = match args.mode {
        Mode::Scene(model) => serve(
            &mut input,
            &mut output,
            &mut OnnxEmbedder::load(&args.runtime, &model, args.threads),
        ),
        Mode::Animals {
            detector,
            classifier,
            names,
            vectors,
        } => serve_animals(
            &mut input,
            &mut output,
            &mut AnimalModels::load(
                &args.runtime,
                &detector,
                &classifier,
                &names,
                &vectors,
                args.threads,
            ),
        ),
    };
    if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn arguments(mut args: impl Iterator<Item = OsString>) -> Option<Arguments> {
    let mut flags = HashMap::new();
    while let Some(flag) = args.next() {
        let flag = flag.to_str()?.to_owned();
        if ![
            "--runtime",
            "--model",
            "--threads",
            "--detector",
            "--classifier",
            "--species-names",
            "--species-vectors",
        ]
        .contains(&flag.as_str())
        {
            return None;
        }
        if flags.insert(flag, args.next()?).is_some() {
            return None;
        }
    }
    let runtime = PathBuf::from(flags.remove("--runtime")?);
    let threads = flags
        .remove("--threads")?
        .to_str()?
        .parse::<usize>()
        .ok()
        .filter(|n| *n > 0)?;
    let mode = if let Some(detector) = flags.remove("--detector") {
        Mode::Animals {
            detector: detector.into(),
            classifier: flags.remove("--classifier")?.into(),
            names: flags.remove("--species-names")?.into(),
            vectors: flags.remove("--species-vectors")?.into(),
        }
    } else {
        Mode::Scene(flags.remove("--model")?.into())
    };
    flags.is_empty().then_some(Arguments {
        runtime,
        threads,
        mode,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(s: &str) -> Option<Arguments> {
        arguments(s.split_whitespace().map(OsString::from))
    }
    #[test]
    fn accepts_only_complete_unmixed_modes() {
        let scene = "--runtime r --model m --threads 4";
        let animals = "--runtime r --detector d --classifier c --species-names n --species-vectors v --threads 4";
        assert!(matches!(parse(scene).unwrap().mode, Mode::Scene(_)));
        assert!(matches!(parse(animals).unwrap().mode, Mode::Animals { .. }));
        for invalid in [
            format!("{scene} --detector d"),
            format!("{animals} --model m"),
            animals.replace("--classifier c", ""),
            animals.replace("--detector d", ""),
            scene.replace("--threads 4", "--threads 0"),
            format!("{scene} --model m"),
            format!("{scene} --unknown x"),
            format!("{scene} --classifier"),
        ] {
            assert!(parse(&invalid).is_none(), "{invalid}");
        }
    }
}
