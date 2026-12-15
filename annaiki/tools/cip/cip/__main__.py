"""cip: the Annaiki continuous improvement pipeline.

  python -m cip run AREA [--focus]        every stage below, in order
  python -m cip scan AREA [--fetch]       fetch, build, find sites, run the checks
  python -m cip observe AREA [options]    gather evidence, triage it
  python -m cip reconcile AREA            observations to proposals and promotions
  python -m cip propose AREA              ready findings to change files, a site each
  python -m cip review AREA [--model m]   the review tier: check readings, review drafted edits
  python -m cip deep AREA [--limit n] [--min-severity n]
                                          the deep tier: everything still promoted
  python -m cip report AREA               what the catalog holds, and the spend
  python -m cip show AREA FINDING         one finding with its evidence

AREA names tools/cip/areas/AREA.toml (or is a path to one)."""

from __future__ import annotations

import argparse
import json
import sys

from . import http, pipeline


def main(argv: list[str] | None = None) -> None:
    p = argparse.ArgumentParser(prog="cip", description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    ru = sub.add_parser("run")
    ru.add_argument("area")
    ru.add_argument("--fetch", action="store_true")
    ru.add_argument("--focus", action="store_true", help="only findings on the area's focus roads")
    ru.add_argument("--no-deep", action="store_true", help="stop before the deep tier")
    ru.add_argument("--offline", action="store_true")
    s = sub.add_parser("scan")
    s.add_argument("area")
    s.add_argument("--fetch", action="store_true", help="fetch the area's data again first")
    o = sub.add_parser("observe")
    o.add_argument("area")
    o.add_argument("--rules", default="", help="comma-separated rules to observe (default: all that need evidence)")
    o.add_argument("--status", default="open", help="comma-separated statuses to take (default: open)")
    o.add_argument("--focus", action="store_true", help="only findings on the area's focus roads")
    o.add_argument("--limit", type=int, default=0)
    o.add_argument("--model", default="")
    o.add_argument("--workers", type=int, default=6)
    r = sub.add_parser("reconcile")
    r.add_argument("area")
    pr = sub.add_parser("propose")
    pr.add_argument("area")
    pr.add_argument("--offline", action="store_true", help="against the area's data instead of the live API")
    rv = sub.add_parser("review")
    rv.add_argument("area")
    rv.add_argument("--model", default="")
    dp = sub.add_parser("deep")
    dp.add_argument("area")
    dp.add_argument("--model", default="")
    dp.add_argument("--limit", type=int, default=0)
    dp.add_argument("--min-severity", type=int, default=0, help="least severity to spend on (default: the tier's own)")
    rp = sub.add_parser("report")
    rp.add_argument("area")
    sh = sub.add_parser("show")
    sh.add_argument("area")
    sh.add_argument("finding")
    args = p.parse_args(argv)

    if args.cmd == "run":
        from . import deep, llm, propose, reconcile, report, review
        from .observe import Observer

        ctx = pipeline.context(args.area, fetch=args.fetch)
        steps = {"scan": pipeline.scan(ctx)}
        fs = [f for f in ctx.catalog.findings(ctx.area.name, ("open",)) if json.loads(f["needs"]) and (not args.focus or f["site_focus"])]
        steps["observe"] = Observer(ctx.area, ctx.data, ctx.sites, ctx.catalog).observe(fs)
        steps["reconcile"] = reconcile.run(ctx)
        steps["review"] = review.run(ctx, llm.TIERS["review"])
        if not args.no_deep:
            steps["deep"] = deep.run(ctx, llm.TIERS["deep"])
        steps["propose"] = propose.run(ctx, live=not args.offline)
        print(json.dumps(steps))
        print(report.text(ctx))
    elif args.cmd == "scan":
        ctx = pipeline.context(args.area, fetch=args.fetch)
        print(json.dumps(pipeline.scan(ctx)))
    elif args.cmd == "observe":
        from . import llm
        from .observe import Observer

        ctx = pipeline.context(args.area)
        status = tuple(args.status.split(","))
        rules = tuple(x for x in args.rules.split(",") if x) or None
        fs = [f for f in ctx.catalog.findings(ctx.area.name, status, rules) if json.loads(f["needs"]) and (not args.focus or f["site_focus"])]
        if args.limit:
            fs = fs[: args.limit]
        obs = Observer(ctx.area, ctx.data, ctx.sites, ctx.catalog, args.model or llm.TIERS["triage"])
        out = obs.observe(fs, args.workers)
        out["findings"] = len(fs)
        out["http"] = http.stats
        print(json.dumps(out))
    elif args.cmd == "reconcile":
        from . import reconcile

        ctx = pipeline.context(args.area)
        print(json.dumps(reconcile.run(ctx)))
    elif args.cmd == "propose":
        from . import propose

        ctx = pipeline.context(args.area)
        print(json.dumps(propose.run(ctx, live=not args.offline)))
    elif args.cmd == "review":
        from . import llm, review

        ctx = pipeline.context(args.area)
        print(json.dumps(review.run(ctx, args.model or llm.TIERS["review"])))
    elif args.cmd == "deep":
        from . import deep, llm

        ctx = pipeline.context(args.area)
        print(json.dumps(deep.run(ctx, args.model or llm.TIERS["deep"], args.limit, min_severity=args.min_severity or deep.MIN_SEVERITY)))
    elif args.cmd == "report":
        from . import report

        ctx = pipeline.context(args.area)
        print(report.text(ctx))
    elif args.cmd == "show":
        from . import report

        ctx = pipeline.context(args.area)
        print(report.finding(ctx, args.finding))


if __name__ == "__main__":
    main(sys.argv[1:])
