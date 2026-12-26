/*
 * Justified "contact sheet" rows. Shared by the app grid and the gallery site.
 *
 * packRows(items, containerW, {gap, mat, targetH}) → [{ cells:[{item,w,h}], h }]
 *   item.w / item.h are the photo's display dimensions (any unit). Rows are
 *   filled to the container width at roughly targetH tall; the last row is not
 *   stretched beyond targetH*1.35 so a lone photo does not become a poster.
 *   Cell w/h are the PHOTO size — add 2*mat for the framed cell box.
 */
export function packRows(items, containerW, { gap = 18, mat = 16, targetH = 280 } = {}) {
  const rows = [];
  let row = [], arSum = 0;
  const flush = (isLast) => {
    if (!row.length) return;
    const n = row.length;
    const available = containerW - n * 2 * mat - (n - 1) * gap;
    let h = available / arSum;
    if (isLast) h = Math.min(h, targetH * 1.35);
    if (!isFinite(h) || h <= 0) h = targetH;
    rows.push({ cells: row.map((it) => ({ item: it, w: aspect(it) * h, h })), h });
    row = []; arSum = 0;
  };
  for (const it of items) {
    row.push(it);
    arSum += aspect(it);
    const n = row.length;
    const rowW = arSum * targetH + n * 2 * mat + (n - 1) * gap;
    if (rowW >= containerW) flush(false);
  }
  flush(true);
  return rows;
}

export function aspect(it) {
  const w = Number(it.w), h = Number(it.h);
  return (w > 0 && h > 0) ? w / h : 1.5;
}

/* Section-aware layout for the app grid: items grouped by `keyOf(item)` get a
 * header block before each group. Returns absolutely-positioned blocks:
 *   { kind:"head", key, top, h }
 *   { kind:"row",  top, h, cells:[{ item, x, w, h }] }   (w/h = framed box)
 */
export function layoutSections(items, containerW, { gap = 18, mat = 16, targetH = 280, headH = 44, keyOf = () => "" } = {}) {
  const blocks = [];
  let top = 0;
  let group = [], groupKey = null;
  const flushGroup = () => {
    if (!group.length) return;
    if (groupKey !== null && groupKey !== undefined) {
      blocks.push({ kind: "head", key: groupKey, top, h: headH });
      top += headH;
    }
    for (const r of packRows(group, containerW, { gap, mat, targetH })) {
      let x = 0;
      const cells = r.cells.map((c) => {
        const box = { item: c.item, x, w: c.w + 2 * mat, h: c.h + 2 * mat };
        x += box.w + gap;
        return box;
      });
      blocks.push({ kind: "row", top, h: r.h + 2 * mat, cells });
      top += r.h + 2 * mat + gap;
    }
    group = [];
  };
  for (const it of items) {
    const k = keyOf(it);
    if (group.length && k !== groupKey) flushGroup();
    groupKey = k;
    group.push(it);
  }
  flushGroup();
  return { blocks, height: Math.max(0, top - gap) };
}
