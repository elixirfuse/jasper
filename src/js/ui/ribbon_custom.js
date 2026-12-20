/* ═══════════════════════════════════════════════════════
   JASPER UI — ribbon_custom.js
   Right-click the ribbon to hide, show and reorder its icons. Stored per
   vault as `ribbon_layout`: { order: [action], hidden: [action] }.
   ═══════════════════════════════════════════════════════ */

'use strict';

const _RIBBON_DIVIDER = '|';
let _ribbonDefaultOrder = null;

function _ribbonKey(el) {
  return el.dataset.action || _RIBBON_DIVIDER;
}

function _ribbonLayout(config) {
  const raw = (config && config.ribbon_layout) || {};
  const strings = list => (Array.isArray(list) ? list.filter(v => typeof v === 'string') : []);
  return { order: strings(raw.order), hidden: strings(raw.hidden) };
}

// Hiding uses its own class: `hidden` on these buttons belongs to the core
// plugin that owns each one.
function applyRibbonLayout(config) {
  const box = document.querySelector('.ribbon-icons');
  if (!box) return;
  if (!_ribbonDefaultOrder) _ribbonDefaultOrder = Array.from(box.children);
  const { order, hidden } = _ribbonLayout(config);
  const rank = el => {
    const i = order.indexOf(_ribbonKey(el));
    return i < 0 ? order.length + _ribbonDefaultOrder.indexOf(el) : i;
  };
  // Plugin icons added later are not in the default list; leave them in place.
  _ribbonDefaultOrder.slice().sort((a, b) => rank(a) - rank(b)).forEach(el => {
    box.appendChild(el);
    el.classList.toggle('ribbon-user-hidden', !!el.dataset.action && hidden.includes(el.dataset.action));
  });
}

function _saveRibbonLayout(layout) {
  _setVaultConfigKey('ribbon_layout', layout);
  state.vaultConfig = Object.assign({}, state.vaultConfig, { ribbon_layout: layout });
  applyRibbonLayout(state.vaultConfig);
}

function _ribbonMenuItems(target) {
  const box = document.querySelector('.ribbon-icons');
  const layout = _ribbonLayout(state.vaultConfig);
  const items = [];
  const action = target && target.dataset.action;
  if (action) {
    const siblings = Array.from(box.children).filter(el => !el.classList.contains('ribbon-user-hidden'));
    const at = siblings.indexOf(target);
    const move = step => {
      const order = Array.from(box.children).map(_ribbonKey);
      const from = order.indexOf(action);
      const to = order.indexOf(_ribbonKey(siblings[at + step]));
      order.splice(from, 1);
      order.splice(to, 0, action);
      _saveRibbonLayout({ order, hidden: layout.hidden });
    };
    const labelName = target.title || target.getAttribute('data-tooltip-title') || target.getAttribute('aria-label') || '';
    items.push(
      { label: I18n.t('ribbon.hide', { name: labelName }), action: () => _saveRibbonLayout({ order: layout.order, hidden: [...layout.hidden, action] }) },
      { label: I18n.t('ribbon.move_up'), disabled: at <= 0, action: () => move(-1) },
      { label: I18n.t('ribbon.move_down'), disabled: at >= siblings.length - 1, action: () => move(1) },
    );
  }
  box.querySelectorAll('.ribbon-user-hidden').forEach(el => {
    const labelName = el.title || el.getAttribute('data-tooltip-title') || el.getAttribute('aria-label') || '';
    items.push({
      label: I18n.t('ribbon.show', { name: labelName }),
      action: () => _saveRibbonLayout({ order: layout.order, hidden: layout.hidden.filter(a => a !== el.dataset.action) }),
    });
  });
  return items;
}

document.addEventListener('contextmenu', e => {
  if (!e.target.closest || !e.target.closest('#ribbon .ribbon-icons, #ribbon')) return;
  const icon = e.target.closest('.ribbon-icons .ribbon-icon');
  const items = _ribbonMenuItems(icon);
  if (!items.length) return;
  e.preventDefault();
  e.stopPropagation();
  showContextMenu(e.clientX, e.clientY, items);
});
