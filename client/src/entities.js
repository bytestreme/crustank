export function merge(items, changed, goneIds) {
  const result = items.filter((item) => !goneIds.includes(item.id));
  for (const item of changed) {
    const index = result.findIndex((other) => other.id === item.id);
    if (index === -1) {
      result.push(item);
    } else {
      result[index] = item;
    }
  }
  return result;
}

export function createViews(layer, create, update = () => {}) {
  const views = new Map();
  return (items) => {
    const alive = new Set();
    for (const item of items) {
      let view = views.get(item.id);
      if (view === undefined) {
        view = create(item);
        views.set(item.id, view);
        layer.addChild(view);
      }
      update(view, item);
      alive.add(item.id);
    }
    for (const [id, view] of views) {
      if (!alive.has(id)) {
        view.destroy({ children: true });
        views.delete(id);
      }
    }
  };
}
