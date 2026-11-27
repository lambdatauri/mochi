"""Create a private local scorecard and validate owner-entered quality scores."""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
from html import escape
import json
import re
from pathlib import Path
import sys


MIN_IMAGES = 50


def validate_review_cases(reviews: list[dict], images: Path) -> None:
    if len(reviews) < MIN_IMAGES:
        raise ValueError(f"quality review needs at least {MIN_IMAGES} images")
    cases = [review.get("case") for review in reviews]
    if cases != list(range(1, len(reviews) + 1)):
        raise ValueError("review cases must be consecutive from 1")
    for review in reviews:
        name = review.get("image")
        if (not isinstance(name, str) or Path(name).name != name or "\\" in name
                or not name.lower().endswith(".jpg")):
            raise ValueError("review contains an invalid image name")
        image_path = images / name
        if image_path.is_symlink() or not image_path.is_file():
            raise ValueError(f"review image missing: case {review['case']}")


def scorecard_html(reviews: list[dict], label: str = "bonsai") -> str:
    if not re.fullmatch(r"[a-z0-9][a-z0-9-]{0,62}", label):
        raise ValueError("label must be lowercase letters, digits, and hyphens")
    cards = []
    for review in reviews:
        case = review["case"]
        name = escape(review["image"], quote=True)
        response = escape(review.get("response") or "No response")
        cards.append(
            f'<section class="case" data-case="{case}">'
            f'<h2>Case {case}</h2><img src="{name}" alt="Case {case}" loading="lazy">'
            f'<pre>{response}</pre>'
            '<label>Description accuracy <select class="description">'
            '<option value="">Choose</option><option>0</option><option>1</option><option>2</option>'
            '</select></label>'
            '<label>Tag relevance <select class="tags">'
            '<option value="">Choose</option><option>0</option><option>1</option><option>2</option>'
            '</select></label>'
            '<label>Hallucination <select class="hallucination">'
            '<option value="">Choose</option><option value="false">No</option>'
            '<option value="true">Yes</option></select></label></section>'
        )
    return (
        '<!doctype html><html lang="en"><meta charset="utf-8">'
        '<meta http-equiv="Content-Security-Policy" '
        'content="default-src \'none\'; img-src \'self\' file:; style-src \'unsafe-inline\'; '
        'script-src \'unsafe-inline\'">'
        '<title>Mochi private quality review</title>'
        '<style>body{font:16px system-ui;max-width:960px;margin:2rem auto;padding:0 1rem}'
        '.case{border-top:1px solid #aaa;padding:1.5rem 0}img{display:block;max-width:100%;'
        'max-height:600px}pre{white-space:pre-wrap;overflow-wrap:anywhere;background:#eee;padding:1rem}'
        'label{display:inline-block;margin:1rem 1rem 0 0}select{font-size:1rem}</style>'
        f'<h1>Private quality review: {label}</h1>'
        '<p>Score the photograph against the response. 0 = wrong, 1 = partly right, '
        '2 = accurate/relevant. Mark hallucination when a factual claim is unsupported. '
        'This page runs locally and makes no network requests.</p>'
        '<p>Choices are saved in this browser as you go, so you can close the page and return.</p>'
        '<button id="export">Export scores JSON</button><p id="status"></p>'
        + "".join(cards)
        + f'<script>const key="mochi-quality-{label}";'
        'let saved={};try{saved=JSON.parse(localStorage.getItem(key))||{}}catch(e){}'
        'for(const row of document.querySelectorAll(".case")){'
        'for(const field of row.querySelectorAll("select")){'
        'const id=row.dataset.case+":"+field.className;'
        'if(saved[id]!==undefined)field.value=saved[id];'
        'field.onchange=()=>{saved[id]=field.value;'
        'try{localStorage.setItem(key,JSON.stringify(saved))}catch(e){}}}}'
        'document.getElementById("export").onclick=()=>{'
        'const rows=[...document.querySelectorAll(".case")];const scores=[];'
        'for(const row of rows){const d=row.querySelector(".description").value;'
        'const t=row.querySelector(".tags").value;'
        'const h=row.querySelector(".hallucination").value;'
        'if(d===""||t===""||h===""){document.getElementById("status").textContent='
        '"Please score every case; first missing: "+row.dataset.case;row.scrollIntoView();return}'
        'scores.push({case:Number(row.dataset.case),description:Number(d),tags:Number(t),'
        'hallucination:h==="true"})}'
        'const blob=new Blob([JSON.stringify({scores},null,2)],{type:"application/json"});'
        'const link=document.createElement("a");link.href=URL.createObjectURL(blob);'
        f'link.download="mochi-quality-scores-{label}.json";'
        'link.click();URL.revokeObjectURL(link.href);'
        'document.getElementById("status").textContent="Scores exported locally"};</script></html>'
    )


def quality_summary(scores: list[dict], technical_report: dict,
                    method: str = "per_case") -> dict:
    count = technical_report.get("image_count")
    if not isinstance(count, int) or count < MIN_IMAGES or len(scores) != count:
        raise ValueError("scores must cover every case in a 50+-image technical report")
    if [score.get("case") for score in scores] != list(range(1, count + 1)):
        raise ValueError("score case IDs must be consecutive and match the report")
    for score in scores:
        for field in ("description", "tags"):
            if type(score.get(field)) is not int or score[field] not in (0, 1, 2):
                raise ValueError(f"invalid {field} score in case {score['case']}")
        if type(score.get("hallucination")) is not bool:
            raise ValueError(f"invalid hallucination score in case {score['case']}")
    description_mean = sum(score["description"] for score in scores) / count
    tag_mean = sum(score["tags"] for score in scores) / count
    hallucination_rate = sum(score["hallucination"] for score in scores) / count
    quality_passed = description_mean >= 1.5 and tag_mean >= 1.5 and hallucination_rate <= 0.05
    if method not in ("per_case", "uniform"):
        raise ValueError("scoring method must be per_case or uniform")
    return {
        "image_count": count,
        "scoring_method": method,
        "mean_description_score": round(description_mean, 3),
        "mean_tag_score": round(tag_mean, 3),
        "hallucination_rate": round(hallucination_rate, 3),
        "quality_passed": quality_passed,
        "technical_passed": technical_report.get("passed") is True,
        "feasibility_passed": quality_passed and technical_report.get("passed") is True,
        "native_package_smoke_pending": True,
    }


def uniform_scores(report: dict, description: int, tags: int,
                   hallucination: bool) -> list[dict]:
    count = report.get("image_count")
    if type(count) is not int or count < MIN_IMAGES:
        raise ValueError("uniform scoring requires a 50+-image technical report")
    if (type(description) is not int or description not in (0, 1, 2)
            or type(tags) is not int or tags not in (0, 1, 2)
            or type(hallucination) is not bool):
        raise ValueError("uniform scores must be 0, 1, or 2")
    return [
        {"case": case, "description": description, "tags": tags,
         "hallucination": hallucination}
        for case in range(1, count + 1)
    ]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    page = sub.add_parser("page", help="write a local scorecard beside the JPEG previews")
    page.add_argument("--review", type=Path, required=True)
    page.add_argument("--images", type=Path, required=True)
    page.add_argument("--output", type=Path, required=True)
    page.add_argument("--label", default="bonsai",
                      help="run name shown on the page and in the exported file name")
    score = sub.add_parser("score", help="validate exported scores against a technical report")
    score.add_argument("--scores", type=Path, required=True)
    score.add_argument("--report", type=Path, required=True)
    score.add_argument("--output", type=Path, required=True)
    uniform = sub.add_parser(
        "uniform-score", help="record an owner's explicitly uniform per-image scores"
    )
    uniform.add_argument("--report", type=Path, required=True)
    uniform.add_argument("--output", type=Path, required=True)
    uniform.add_argument("--description", type=int, choices=(0, 1, 2), required=True)
    uniform.add_argument("--tags", type=int, choices=(0, 1, 2), required=True)
    uniform.add_argument("--hallucination", choices=("yes", "no"), required=True)
    args = parser.parse_args()
    if args.output.exists():
        parser.error("refusing to overwrite an existing output")
    repo_root = Path(__file__).resolve().parent.parent
    if args.output.resolve().is_relative_to(repo_root):
        parser.error("private review output must stay outside the repository")
    try:
        if args.command == "page":
            if args.output.parent.resolve() != args.images.resolve():
                raise ValueError("scorecard HTML must be beside its JPEG previews")
            reviews = json.loads(args.review.read_text(encoding="utf-8"))
            validate_review_cases(reviews, args.images)
            args.output.write_text(scorecard_html(reviews, args.label), encoding="utf-8")
            print(f"Private scorecard ready: {args.output}")
        elif args.command == "uniform-score":
            report = json.loads(args.report.read_text(encoding="utf-8"))
            scores = uniform_scores(
                report, args.description, args.tags, args.hallucination == "yes"
            )
            quality_summary(scores, report, "uniform")
            record = {
                "method": "uniform",
                "owner_attested_at": datetime.now(timezone.utc).isoformat(timespec="seconds"),
                "technical_report_sha256": hashlib.sha256(args.report.read_bytes()).hexdigest(),
                "scores": scores,
            }
            args.output.write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
            print(f"Recorded {len(scores)} owner-confirmed uniform scores: {args.output}")
        else:
            exported = json.loads(args.scores.read_text(encoding="utf-8"))
            report = json.loads(args.report.read_text(encoding="utf-8"))
            summary = quality_summary(
                exported["scores"], report, exported.get("method", "per_case")
            )
            args.output.write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
            print(json.dumps(summary, indent=2))
            return 0 if summary["feasibility_passed"] else 1
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"Quality review failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
