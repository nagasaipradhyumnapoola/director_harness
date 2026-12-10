def fmt_row(cells):
    return " | ".join(str(c) for c in cells)


def render(rows):
    return "\n".join(fmt_row(r) for r in rows)
