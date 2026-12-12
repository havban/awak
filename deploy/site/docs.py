#!/usr/bin/env python3
"""Turns docs/plugins.md, docs/control-mcp.md and docs/plugin-api.md into the site's plugin page,
docs/plugins/index.html, docs/reviews-and-jira.md into docs/reviews/index.html and
docs/multiple-accounts.md into docs/accounts/index.html and docs/codex.md into
docs/codex/index.html (committed, so
the site build needs nothing extra).

    python3 deploy/site/docs.py        (from the repository; needs python3-markdown)

The repository is private, so links to its files become plain paths."""
import html, pathlib, re, markdown

root = pathlib.Path(__file__).resolve().parents[2]
out = pathlib.Path(__file__).resolve().parent / "docs" / "plugins" / "index.html"


def convert(name, prefix):
    s = (root / "docs" / name).read_text()
    s = s.replace("](plugin-api.md#events)", "](#events)").replace("](plugin-api.md)", "](#api)").replace("](plugins.md)", "](#guide)").replace("](control-mcp.md)", "](#control)")
    # Links into the (private) repository: the path, as code.
    s = re.sub(r"\[([^\]]+)\]\(\.\./([^)]+)\)", lambda m: m.group(1) if m.group(1).startswith("`") else f"`{m.group(2)}`", s)
    s = re.sub(r"^# .*\n", "", s, count=1)
    h = markdown.markdown(s, extensions=["tables", "fenced_code", "toc"])
    ids = re.findall(r'<h2 id="([^"]+)">(.*?)</h2>', h)
    for i, _ in ids:
        h = h.replace(f'<h2 id="{i}"', f'<h2 id="{prefix}{i}"')
    toc = "".join(f'<li><a href="#{prefix}{i}">{re.sub("<[^>]+>", "", t)}</a></li>' for i, t in ids)
    return h.replace("<table>", '<div class="tbl"><table>').replace("</table>", "</table></div>"), toc


guide, gtoc = convert("plugins.md", "g-")
control, ctoc = convert("control-mcp.md", "c-")
api, atoc = convert("plugin-api.md", "")
page = (pathlib.Path(__file__).resolve().parent / "docs" / "plugins.template.html").read_text()
page = page.replace("__GUIDE_TOC__", gtoc).replace("__API_TOC__", atoc).replace("__CONTROL_TOC__", ctoc).replace("__CONTROL__", control).replace("__GUIDE__", guide).replace("__API__", api)
out.parent.mkdir(parents=True, exist_ok=True)
out.write_text(page)
print(f"wrote {out.relative_to(root)}")


body, btoc = convert("reviews-and-jira.md", "")
page = (pathlib.Path(__file__).resolve().parent / "docs" / "reviews.template.html").read_text()
rout = out.parent.parent / "reviews" / "index.html"
rout.parent.mkdir(parents=True, exist_ok=True)
rout.write_text(page.replace("__TOC__", btoc).replace("__BODY__", body))
print(f"wrote {rout.relative_to(root)}")


body, atoc2 = convert("multiple-accounts.md", "")
page = (pathlib.Path(__file__).resolve().parent / "docs" / "accounts.template.html").read_text()
aout = out.parent.parent / "accounts" / "index.html"
aout.parent.mkdir(parents=True, exist_ok=True)
aout.write_text(page.replace("__TOC__", atoc2).replace("__BODY__", body))
print(f"wrote {aout.relative_to(root)}")


body, ctoc2 = convert("codex.md", "")
page = (pathlib.Path(__file__).resolve().parent / "docs" / "codex.template.html").read_text()
cout = out.parent.parent / "codex" / "index.html"
cout.parent.mkdir(parents=True, exist_ok=True)
cout.write_text(page.replace("__TOC__", ctoc2).replace("__BODY__", body))
print(f"wrote {cout.relative_to(root)}")
