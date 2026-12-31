const root = document.documentElement;
const savedTheme = localStorage.getItem('exam-theme') || 'dark';
root.dataset.theme = savedTheme;

function updateThemeButton() {
  const button = document.querySelector('[data-theme-toggle]');
  if (!button) return;
  const dark = root.dataset.theme === 'dark';
  button.setAttribute('aria-label', dark ? '切换为浅色' : '切换为深色');
  button.title = dark ? '浅色模式' : '深色模式';
  button.innerHTML = dark
    ? '<svg viewBox="0 0 24 24"><path d="M21 12.8A9 9 0 1 1 11.2 3 7 7 0 0 0 21 12.8Z"/></svg>'
    : '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.93 4.93l1.42 1.42M17.66 17.66l1.41 1.41M2 12h2M20 12h2M4.93 19.07l1.42-1.42M17.66 6.34l1.41-1.41"/></svg>';
}

document.querySelector('[data-theme-toggle]')?.addEventListener('click', () => {
  root.dataset.theme = root.dataset.theme === 'dark' ? 'light' : 'dark';
  localStorage.setItem('exam-theme', root.dataset.theme);
  updateThemeButton();
});
for (const button of document.querySelectorAll('[data-window-action]')) {
  button.addEventListener('click', () => window.desktop.window(button.dataset.windowAction));
}
updateThemeButton();
