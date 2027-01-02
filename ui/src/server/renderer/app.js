const typeLabels = { single: '单选', multiple: '多选', judge: '判断', blank: '填空', essay: '简答' };
const sortLabels = { studentId: '学号', score: '成绩', progress: '答题进度' };
const filterLabels = { online: '在线', loggedIn: '登录', submitted: '提交' };
const connectionOnlyGroup = 'connection-only';
const classViewStates = new Map();
let dashboardUrl = null;
let refreshing = false;
let currentView = localStorage.getItem('server-student-view') === 'grid' ? 'grid' : 'list';
let latestStudents = [];
let lastStudentsSignature = '';
let lastAddressSignature = '';
let refreshFailed = false;
let currentPaperReady = false;
let activeProfileEdit = null;
let pendingProfileEdit = null;
let profileModalClosing = false;
let profileEditEnabled = localStorage.getItem('server-profile-edit-enabled') !== 'false';
let studentStatusEnabled = localStorage.getItem('server-student-status-enabled') !== 'false';
let detailedProgressEnabled = localStorage.getItem('server-detailed-progress-enabled') !== 'false';
let timeInfoEnabled = localStorage.getItem('server-time-info-enabled') !== 'false';
let ipInfoEnabled = localStorage.getItem('server-ip-info-enabled') !== 'false';

function element(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function badge(text, mode = '') {
  return element('span', `badge ${mode}`, text);
}

function statusIcon(active, label) {
  const icon = element('span', `status-mark ${active ? 'success' : 'danger'}`);
  icon.setAttribute('role', 'img');
  icon.setAttribute('aria-label', label);
  icon.title = label;
  icon.innerHTML = active
    ? '<svg viewBox="0 0 20 20"><path d="m4 10 4 4 8-8"/></svg>'
    : '<svg viewBox="0 0 20 20"><path d="m6 6 8 8M14 6l-8 8"/></svg>';
  return icon;
}

function scheduleToastAutoHide(delay) {
  const node = document.getElementById('toast');
  clearTimeout(toast.timer);
  toast.startedAt = Date.now();
  toast.duration = delay;
  toast.timer = setTimeout(() => {
    if (node.matches(':hover')) { scheduleToastAutoHide(500); return; }
    node.classList.add('hidden');
  }, delay);
}

function toast(message, tone) {
  const resolvedTone = tone || (/失败|无法|错误/.test(message) ? 'danger' : 'success');
  const node = document.getElementById('toast');
  document.getElementById('toast-text').textContent = message;
  node.classList.toggle('toast-danger', resolvedTone === 'danger');
  node.classList.toggle('toast-success', resolvedTone !== 'danger');
  node.classList.remove('hidden');
  scheduleToastAutoHide(10000);
}

document.getElementById('toast-close').addEventListener('click', () => {
  const node = document.getElementById('toast');
  clearTimeout(node.timer);
  clearTimeout(toast.timer);
  node.classList.add('hidden');
});

document.getElementById('toast').addEventListener('mouseenter', () => clearTimeout(toast.timer));
document.getElementById('toast').addEventListener('mouseleave', () => {
  const node = document.getElementById('toast');
  if (!node.classList.contains('hidden')) {
    const remaining = Math.max(300, (toast.duration || 10000) - (Date.now() - (toast.startedAt || Date.now())));
    scheduleToastAutoHide(remaining);
  }
});

function percentage(value) {
  const container = element('span', 'progress-percent');
  container.append(
    element('span', 'percent-number', String(value)),
    element('span', 'percent-symbol', '%'),
  );
  return container;
}

function progressRatio(progress) {
  const values = Object.values(progress);
  const answered = values.reduce((sum, value) => sum + value.answered, 0);
  const total = values.reduce((sum, value) => sum + value.total, 0);
  return total ? answered / total : 0;
}

function progressPercentage(progress) {
  return Math.round(progressRatio(progress) * 100);
}

function getClassViewState(classId) {
  if (!classViewStates.has(classId)) {
    classViewStates.set(classId, { sortKey: 'studentId', sortDirection: 'asc', filters: new Map() });
  }
  return classViewStates.get(classId);
}

function compareStudents(left, right, state) {
  const direction = state.sortDirection === 'asc' ? 1 : -1;
  if (state.sortKey === 'studentId') {
    return String(left.studentId).localeCompare(String(right.studentId), 'zh-CN', { numeric: true }) * direction;
  }
  if (state.sortKey === 'score') {
    const leftScore = left.submitted && left.score !== null ? left.score : null;
    const rightScore = right.submitted && right.score !== null ? right.score : null;
    if (leftScore === null || rightScore === null) {
      if (leftScore === rightScore) return 0;
      return leftScore === null ? 1 : -1;
    }
    return (leftScore - rightScore) * direction;
  }
  return (progressRatio(left.progress) - progressRatio(right.progress)) * direction;
}

function visibleMembers(members, state) {
  return members
    .filter((student) => [...state.filters].every(([filter, mode]) => Boolean(student[filter]) === (mode === 1)))
    .sort((left, right) => compareStudents(left, right, state));
}

function renderClassControls(classId, state) {
  const controls = element('div', 'class-controls');
  const groups = [
    ['排序', 'sort', sortLabels],
    ['筛选', 'filter', filterLabels],
  ];
  for (const [groupLabel, kind, labels] of groups) {
    const group = element('div', 'class-control-group');
    const buttons = element('div', 'class-control-buttons');
    for (const [key, label] of Object.entries(labels)) {
      const filterMode = kind === 'filter' ? (state.filters.get(key) || 0) : 0;
      const active = kind === 'sort' ? state.sortKey === key : filterMode !== 0;
      const button = element('button', `class-control-button${active ? ' active' : ''}${filterMode === 2 ? ' negative' : ''}`);
      button.type = 'button';
      button.dataset.classId = classId;
      button.dataset[kind] = key;
      button.setAttribute('aria-pressed', String(active));
      const direction = kind === 'sort' && active ? (state.sortDirection === 'asc' ? ' ↑' : ' ↓') : '';
      if (kind === 'filter') button.appendChild(element('span', 'filter-button-label', label));
      else button.textContent = label + direction;
      if (kind === 'filter') {
        const stateLabel = filterMode === 1 ? '筛选符合' : (filterMode === 2 ? '筛选不符合' : '不筛选');
        button.title = `${label}：${stateLabel}`;
        button.dataset.filterState = String(filterMode);
      }
      buttons.appendChild(button);
    }
    group.append(element('span', 'class-control-label', groupLabel), buttons);
    controls.appendChild(group);
  }
  return controls;
}

function formatClock(value) {
  if (!value) return '—';
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return '—';
  return [date.getHours(), date.getMinutes(), date.getSeconds()].map(part => String(part).padStart(2, '0')).join(':');
}

function createSeparatedValue(text, separator, valueClass) {
  const node = element('span', valueClass);
  if (!text || text === '—') {
    node.textContent = '—';
    return node;
  }
  text.split(separator).forEach((part, index, parts) => {
    if (index) node.appendChild(element('span', 'value-separator', separator));
    node.appendChild(document.createTextNode(part));
  });
  return node;
}

function createClockValue(value) {
  return createSeparatedValue(formatClock(value), ':', 'clock-value');
}

function createIpValue(value) {
  return createSeparatedValue(value || '—', '.', 'ip-value');
}

function renderProgress(progress, showHeading = true, showStudentPercent = false) {
  const wrapper = element('div', 'student-progress');
  if (showHeading) {
    const heading = element('div', 'progress-heading');
    heading.append(element('span', 'progress-label', '答题进度'), percentage(progressPercentage(progress)));
    wrapper.appendChild(heading);
  }
  if (!detailedProgressEnabled) {
    wrapper.classList.add('summary-progress');
    if (!showHeading) wrapper.appendChild(percentage(progressPercentage(progress)));
    return wrapper;
  }

  const list = element('div', 'progress-list');
  const entries = Object.entries(typeLabels).filter(([key]) => progress[key]);
  entries.forEach(([key, label], entryIndex) => {
    const value = progress[key];
    const complete = value.answered === value.total;
    const item = element('span', `progress-item ${complete ? 'complete' : ''}`);
    const squares = element('span', 'progress-squares');
    if (!showHeading && entryIndex === entries.length - 1) {
      const columnCount = Math.min(value.total, 10);
      squares.style.gridTemplateColumns = `repeat(${columnCount}, 6px)`;
      const lastWidth = Math.max(0, columnCount * 8 - 2);
      squares.style.width = `${lastWidth}px`;
      squares.style.maxWidth = `${lastWidth}px`;
    }
    squares.setAttribute('aria-label', `${label}：已答${value.answered}题，共${value.total}题`);
    for (let index = 0; index < value.total; index += 1) {
      const done = Array.isArray(value.flags) ? Boolean(value.flags[index]) : index < value.answered;
      squares.appendChild(element('span', `progress-square ${done ? 'answered' : 'unanswered'}`));
    }
    item.append(element('span', 'progress-type', label), squares);
    list.appendChild(item);
  });
  if (showStudentPercent && list.children.length) {
    const studentPercent = percentage(progressPercentage(progress));
    studentPercent.classList.add('student-row-percent');
    list.appendChild(studentPercent);
  }
  if (!list.children.length) list.appendChild(element('span', 'muted', '暂无记录'));
  wrapper.appendChild(list);
  return wrapper;
}

function createStudentDeleteButton(student) {
  const button = element('button', 'student-delete-button');
  button.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 7h16M9 7V4h6v3M7 7l1 14h8l1-14M10 11v6M14 11v6"/></svg>';
  button.type = 'button';
  button.dataset.deleteStudent = student.clientId;
  button.title = `删除 ${student.name || '该考生'} 的考试进度`;
  button.setAttribute('aria-label', `删除考生 ${student.name || student.clientId}`);
  return button;
}

function createProfileField(student, field, tag, className) {
  const node = element(tag, className);
  const canEdit = profileEditEnabled && (student.loggedIn || student.submitted);
  const text = element('span', 'student-profile-text', student[field] || '—');
  node.classList.add('student-profile-field');
  node.appendChild(text);
  if (canEdit) {
    const button = element('button', 'student-profile-button');
    button.type = 'button';
    button.dataset.profileClient = student.clientId;
    button.dataset.profileField = field;
    button.title = field === 'name' ? '修改姓名' : '修改学号';
    button.setAttribute('aria-label', button.title);
    button.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 20h9M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4L16.5 3.5Z"/></svg>';
    if (tag === 'td') text.appendChild(button);
    else node.appendChild(button);
  }
  return node;
}

function renderList(members) {
  const scroll = element('div', 'table-scroll');
  const table = document.createElement('table');
  table.innerHTML = `<thead><tr><th>学号</th><th>姓名</th>${studentStatusEnabled ? '<th class="student-status-cell">连接</th><th class="student-status-cell">登录</th><th class="student-status-cell">提交</th>' : ''}<th class="score-header"><div class="score-cell-content">成绩</div></th><th class="progress-cell"><div class="progress-cell-content">答题进度</div></th></tr></thead>`;
  const headerRow = table.querySelector('tr');
  if (timeInfoEnabled) headerRow.append(element('th', 'time-header', '登录时间'), element('th', 'time-header', '提交时间'));
  if (ipInfoEnabled) headerRow.append(element('th', 'ip-header', '登录IP'));
  headerRow.appendChild(element('th', 'table-spacer-column'));
  const body = document.createElement('tbody');
  for (const student of members) {
    const row = document.createElement('tr');
    row.append(
      createProfileField(student, 'studentId', 'td', 'student-id'),
      createProfileField(student, 'name', 'td', 'student-name'),
    );
    if (studentStatusEnabled) {
      const online = element('td', 'student-status-cell');
      online.appendChild(statusIcon(student.online, student.online ? '在线' : '离线'));
      row.appendChild(online);
      const login = element('td', 'student-status-cell');
      login.appendChild(statusIcon(student.loggedIn, student.loggedIn ? '已登录' : '未登录'));
      row.appendChild(login);
      const submitted = element('td', 'student-status-cell');
      submitted.appendChild(statusIcon(student.submitted, student.submitted ? '已提交' : '未提交'));
      row.appendChild(submitted);
    }
    const scoreCell = element('td', 'score-cell');
    const scoreContent = element('div', 'score-cell-content');
    if (student.submitted && student.score !== null) scoreContent.appendChild(element('span', 'score', `${student.score}`));
    else scoreContent.textContent = '—';
    scoreCell.appendChild(scoreContent);
    row.appendChild(scoreCell);
    const progressCell = element('td', 'progress-cell');
    const progressContent = element('div', 'progress-cell-content');
    progressContent.appendChild(renderProgress(student.progress, false, true));
    progressCell.appendChild(progressContent);
    row.appendChild(progressCell);
    if (timeInfoEnabled) {
      for (const time of [student.firstLoginAt, student.submittedAt]) {
        const cell = element('td', 'time-text');
        cell.appendChild(createClockValue(time));
        row.appendChild(cell);
      }
    }
    if (ipInfoEnabled) {
      const cell = element('td', 'ip-text ip-cell');
      cell.appendChild(createIpValue(student.address));
      row.appendChild(cell);
    }
    const spacerCell = element('td', 'table-spacer-column');
    if (student.registered) spacerCell.appendChild(createStudentDeleteButton(student));
    row.appendChild(spacerCell);
    body.appendChild(row);
  }
  table.appendChild(body);
  scroll.appendChild(table);
  return scroll;
}

function renderGrid(members) {
  const grid = element('div', 'student-grid');
  for (const student of members) {
    const card = element('article', 'student-card');
    const header = element('header', 'student-card-header');
    const identity = element('div', 'student-identity');
    const name = createProfileField(student, 'name', 'strong', 'student-name');
    if (student.registered) name.appendChild(createStudentDeleteButton(student));
    identity.append(
      createProfileField(student, 'studentId', 'span', `student-id${student.registered ? '' : ' connection-only-id'}`),
      name,
    );
    header.appendChild(identity);
    if (student.submitted && student.score !== null) {
      const score = element('span', 'score student-card-score');
      score.append(
        element('span', 'score-label', '成绩'),
        element('span', 'score-colon', '：'),
        document.createTextNode(String(student.score)),
      );
      header.appendChild(score);
    }
    card.appendChild(header);

    if (studentStatusEnabled) {
      const statuses = element('div', 'student-card-status');
      statuses.append(
        badge(student.online ? '在线' : '离线', student.online ? 'success' : 'danger'),
        badge(student.loggedIn ? '已登录' : '未登录', student.loggedIn ? 'success' : 'danger'),
        badge(student.submitted ? '已提交' : '未提交', student.submitted ? 'success' : 'danger'),
      );
      card.appendChild(statuses);
    }
    card.appendChild(renderProgress(student.progress));
    if (timeInfoEnabled || ipInfoEnabled) {
      const metaGroup = element('div', 'student-contact-meta');
      const appendMeta = (label, content) => {
        const item = element('span', 'student-meta-item');
        const value = element('span', 'student-meta-value');
        value.append(content);
        item.append(element('span', 'student-meta-label', label), value);
        return item;
      };
      if (timeInfoEnabled) {
        const timeRow = element('div', 'student-meta-row');
        timeRow.append(appendMeta('登录时间：', createClockValue(student.firstLoginAt)), appendMeta('提交时间：', createClockValue(student.submittedAt)));
        metaGroup.appendChild(timeRow);
      }
      if (ipInfoEnabled) {
        const ipRow = element('div', 'student-meta-row');
        ipRow.appendChild(appendMeta('登录IP：', createIpValue(student.address)));
        metaGroup.appendChild(ipRow);
      }
      card.appendChild(metaGroup);
    }
    grid.appendChild(card);
  }
  return grid;
}

function renderClasses(students) {
  const container = document.getElementById('classes');
  container.replaceChildren();
  const groups = new Map();
  for (const student of students) {
    const groupId = student.registered ? student.classId : connectionOnlyGroup;
    if (!groups.has(groupId)) groups.set(groupId, []);
    groups.get(groupId).push(student);
  }
  for (const classId of classViewStates.keys()) {
    if (!groups.has(classId)) classViewStates.delete(classId);
  }
  for (const [classId, members] of groups) {
    const state = getClassViewState(classId);
    const sortedMembers = visibleMembers(members, state);
    const card = element('section', `class-card${currentView === 'grid' ? ' grid-view' : ''}`);
    const header = element('header', 'class-header');
    const studentCount = element('span', 'class-student-count');
    studentCount.append(
      element('span', 'class-count-label', '考生人数：'),
      element('span', 'class-count-number', String(members.length)),
    );
    const classTitle = element('h2');
    if (classId === connectionOnlyGroup) classTitle.textContent = '未登录';
    else classTitle.append(document.createTextNode(classId), element('span', 'class-suffix', '班'));
    header.append(classTitle, studentCount, renderClassControls(classId, state));
    const content = sortedMembers.length
      ? (currentView === 'grid' ? renderGrid(sortedMembers) : renderList(sortedMembers))
      : element('div', 'class-filter-empty', '没有符合筛选条件的考生');
    card.append(header, content);
    container.appendChild(card);
  }
  document.getElementById('empty-state').classList.toggle('hidden', students.length > 0);
}

function renderServerAddress(addresses, port) {
  const signature = JSON.stringify([addresses, port]);
  if (signature === lastAddressSignature) return;
  lastAddressSignature = signature;
  const container = document.getElementById('server-address');
  container.replaceChildren();
  for (const address of addresses.length ? addresses : ['127.0.0.1']) {
    const line = element('span', 'server-address-line');
    line.append(
      element('span', 'address-ip', address),
      element('span', 'address-separator', ':'),
      element('span', 'address-port', String(port)),
    );
    container.appendChild(line);
  }
}

function setView(view) {
  currentView = view;
  localStorage.setItem('server-student-view', view);
  for (const button of document.querySelectorAll('[data-view]')) {
    const active = button.dataset.view === view;
    button.classList.toggle('active', active);
    button.setAttribute('aria-pressed', String(active));
  }
  renderClasses(latestStudents);
}

async function refresh() {
  if (refreshing) return;
  refreshing = true;
  try {
    if (!dashboardUrl) {
      const initial = await window.serverApi.dashboard();
      if (!initial || !initial.httpPort) throw new Error('无法获取服务端端口');
      dashboardUrl = `http://127.0.0.1:${initial.httpPort}/api/dashboard`;
    }
    const response = await fetch(dashboardUrl, { cache: 'no-store' });
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    const data = await response.json();
    document.getElementById('metric-online').textContent = data.students.filter((item) => item.online).length;
    document.getElementById('metric-logged').textContent = data.students.filter((item) => item.loggedIn).length;
    document.getElementById('metric-submitted').textContent = data.students.filter((item) => item.submitted).length;
    currentPaperReady = data.paperReady;
    const titlePaperNode = document.getElementById('titlebar-paper-name');
    const showTitlePaper = currentPaperReady && Boolean(data.paperName);
    titlePaperNode.classList.toggle('hidden', !showTitlePaper);
    if (showTitlePaper) {
      const paperStem = data.paperName.replace(/\.(md|markdown)$/i, '');
      titlePaperNode.textContent = paperStem;
      titlePaperNode.title = paperStem;
    }
    const examStatus = document.getElementById('exam-status');
    const examStatusLabel = currentPaperReady ? '考试进行中' : '考试未开始';
    examStatus.className = currentPaperReady ? 'success' : 'danger';
    examStatus.title = examStatusLabel;
    examStatus.setAttribute('aria-label', examStatusLabel);
    renderImportPaperButton(currentPaperReady);
    document.getElementById('export-grades').disabled = !currentPaperReady;
    document.getElementById('reset-exam').disabled = !currentPaperReady;
    renderServerAddress(data.addresses, data.httpPort);
    const error = document.getElementById('paper-error');
    error.textContent = data.paperError;
    error.classList.toggle('hidden', !data.paperError);

    latestStudents = data.students.filter((item) => item.registered || item.online);
    const signature = JSON.stringify(latestStudents);
    const profileInteractionOpen = Boolean(activeProfileEdit) || !document.getElementById('profile-edit-modal').classList.contains('hidden');
    if (signature !== lastStudentsSignature && !profileInteractionOpen) {
      lastStudentsSignature = signature;
      renderClasses(latestStudents);
    }
    refreshFailed = false;
  } catch (error) {
    if (!refreshFailed) toast('仪表盘数据暂时无法更新，正在自动重试。', 'danger');
    refreshFailed = true;
  } finally {
    refreshing = false;
  }
}

document.getElementById('classes').addEventListener('click', (event) => {
  const editButton = event.target.closest('button[data-profile-client]');
  if (editButton) {
    beginProfileEdit(editButton.dataset.profileClient, editButton.dataset.profileField);
    return;
  }
  if (activeProfileEdit) return;
  const deleteButton = event.target.closest('button[data-delete-student]');
  if (deleteButton) {
    openDeleteStudentModal(deleteButton.dataset.deleteStudent, deleteButton);
    return;
  }
  const button = event.target.closest('button[data-sort], button[data-filter]');
  if (!button) return;
  const classId = button.dataset.classId;
  const filterKey = button.dataset.filter;
  const previousLabelLeft = filterKey ? button.querySelector('.filter-button-label').getBoundingClientRect().left : null;
  const state = getClassViewState(classId);
  if (button.dataset.sort) {
    const key = button.dataset.sort;
    if (state.sortKey === key) state.sortDirection = state.sortDirection === 'asc' ? 'desc' : 'asc';
    else {
      state.sortKey = key;
      state.sortDirection = key === 'studentId' ? 'asc' : 'desc';
    }
  } else if (filterKey) {
    const mode = state.filters.get(filterKey) || 0;
    if (mode === 0) state.filters.set(filterKey, 1);
    else if (mode === 1) state.filters.set(filterKey, 2);
    else state.filters.delete(filterKey);
  }
  renderClasses(latestStudents);
  if (previousLabelLeft !== null) {
    const nextLabel = document.querySelector(`button[data-filter="${filterKey}"][data-class-id="${CSS.escape(classId)}"] .filter-button-label`);
    const offset = previousLabelLeft - nextLabel.getBoundingClientRect().left;
    if (offset) nextLabel.animate([{ transform: `translateX(${offset}px)` }, { transform: 'translateX(0)' }], { duration: 200, easing: 'ease-out' });
  }
});

for (const button of document.querySelectorAll('[data-view]')) {
  button.addEventListener('click', () => setView(button.dataset.view));
}
setView(currentView);

async function importPaper() {
  const result = await window.serverApi.importPaper();
  if (result.error) toast(`试卷导入失败：${result.error}`, 'danger');
  else if (!result.canceled) toast('试卷导入成功，客户端现在可以读取。', 'success');
  refresh();
}
const importPaperIcon = '<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Z"/><path d="M14 2v6h6M12 18v-6M9 15l3-3 3 3"/>';
const deletePaperIcon = '<path d="M4 7h16M9 7V4h6v3M7 7l1 14h8l1-14M10 11v6M14 11v6"/>';
let renderedImportButtonPaperReady = null;

function renderImportPaperButton(paperReady) {
  if (renderedImportButtonPaperReady === paperReady) return;
  renderedImportButtonPaperReady = paperReady;
  const button = document.getElementById('import-paper');
  const label = paperReady ? '删除试卷' : '导入试卷';
  button.title = label;
  button.setAttribute('aria-label', label);
  button.querySelector('svg').innerHTML = paperReady ? deletePaperIcon : importPaperIcon;
  document.getElementById('import-paper-label').textContent = label;
}

document.getElementById('import-paper').addEventListener('click', () => {
  if (currentPaperReady) openDeleteModal();
  else importPaper();
});
const deleteModal = document.getElementById('delete-modal');

function closeDeleteModal() {
  if (deleteModal.classList.contains('hidden')) return;
  deleteModal.classList.add('hidden');
  document.querySelector('.app-shell').inert = false;
  document.querySelector('.titlebar').inert = false;
  document.getElementById('import-paper').focus();
}

function openDeleteModal() {
  document.querySelector('.app-shell').inert = true;
  document.querySelector('.titlebar').inert = true;
  deleteModal.classList.remove('hidden');
  document.getElementById('cancel-delete').focus();
}
document.getElementById('cancel-delete').addEventListener('click', closeDeleteModal);
document.getElementById('confirm-delete').addEventListener('click', async () => {
  const confirmButton = document.getElementById('confirm-delete');
  const cancelButton = document.getElementById('cancel-delete');
  confirmButton.disabled = true;
  cancelButton.disabled = true;
  try {
    await window.serverApi.deletePaper();
    closeDeleteModal();
    toast('当前试卷已删除。', 'success');
    await refresh();
    document.getElementById('import-paper').focus();
  } catch (error) {
    toast(`删除试卷失败：${error.message.replace(/^Error invoking remote method '[^']+': Error: /, '')}`, 'danger');
  } finally {
    confirmButton.disabled = false;
    cancelButton.disabled = false;
  }
});
document.getElementById('export-grades').addEventListener('click', async () => {
  const button = document.getElementById('export-grades');
  button.disabled = true;
  try {
    const result = await window.serverApi.exportGrades();
    toast(`已导出成绩质量分析文档：${result.directory}`, 'success');
  } catch (error) {
    toast(`成绩导出失败：${error.message.replace(/^Error invoking remote method '[^']+': Error: /, '')}`, 'danger');
  } finally {
    button.disabled = !currentPaperReady;
  }
});
const closeExamModal = document.getElementById('close-exam-modal');
let closeExamFocus = null;

function closeCloseExamModal() {
  if (closeExamModal.classList.contains('hidden')) return;
  closeExamModal.classList.add('hidden');
  document.querySelector('.app-shell').inert = false;
  document.querySelector('.titlebar').inert = false;
  closeExamFocus?.focus();
}

function openCloseExamModal() {
  if (!closeExamModal.classList.contains('hidden')) return;
  closeExamFocus = document.activeElement;
  closeExamModal.classList.remove('hidden');
  document.querySelector('.app-shell').inert = true;
  document.querySelector('.titlebar').inert = true;
  document.getElementById('cancel-close-exam').focus();
}

document.addEventListener('click', (event) => {
  if (!currentPaperReady) return;
  const closeButton = event.target.closest?.('[data-window-action="close"]');
  if (!closeButton) return;
  event.preventDefault();
  event.stopPropagation();
  openCloseExamModal();
}, true);

document.getElementById('cancel-close-exam').addEventListener('click', closeCloseExamModal);
document.getElementById('confirm-close-exam').addEventListener('click', () => {
  window.desktop.window('close');
});

const resetModal = document.getElementById('reset-modal');
let resetFocus = null;

function closeResetModal() {
  if (resetModal.classList.contains('hidden')) return;
  resetModal.classList.add('hidden');
  document.querySelector('.app-shell').inert = false;
  document.querySelector('.titlebar').inert = false;
  resetFocus?.focus();
}

function openResetModal() {
  resetFocus = document.getElementById('reset-exam');
  resetModal.classList.remove('hidden');
  document.querySelector('.app-shell').inert = true;
  document.querySelector('.titlebar').inert = true;
  document.getElementById('cancel-reset').focus();
}

document.getElementById('reset-exam').addEventListener('click', openResetModal);
document.getElementById('cancel-reset').addEventListener('click', closeResetModal);
document.getElementById('confirm-reset').addEventListener('click', async () => {
  const confirmButton = document.getElementById('confirm-reset');
  const cancelButton = document.getElementById('cancel-reset');
  confirmButton.disabled = true;
  cancelButton.disabled = true;
  try {
    await window.serverApi.resetExam();
    closeResetModal();
    toast('考试已重置，客户端可以重新登录作答。', 'success');
  } catch (error) {
    toast(`重置考试失败：${error.message.replace(/^Error invoking remote method '[^']+': Error: /, '')}`, 'danger');
  } finally {
    confirmButton.disabled = false;
    cancelButton.disabled = false;
  }
});
const deleteStudentModal = document.getElementById('delete-student-modal');
let pendingDeleteStudentId = null;
let deleteStudentFocus = null;

function closeDeleteStudentModal() {
  if (deleteStudentModal.classList.contains('hidden')) return;
  deleteStudentModal.classList.add('hidden');
  document.querySelector('.app-shell').inert = false;
  document.querySelector('.titlebar').inert = false;
  pendingDeleteStudentId = null;
  if (deleteStudentFocus?.isConnected) deleteStudentFocus.focus();
  deleteStudentFocus = null;
}

function openDeleteStudentModal(clientId, trigger) {
  pendingDeleteStudentId = clientId;
  deleteStudentFocus = trigger;
  deleteStudentModal.classList.remove('hidden');
  document.querySelector('.app-shell').inert = true;
  document.querySelector('.titlebar').inert = true;
  document.getElementById('cancel-delete-student').focus();
}

document.getElementById('cancel-delete-student').addEventListener('click', closeDeleteStudentModal);
document.getElementById('confirm-delete-student').addEventListener('click', async () => {
  const clientId = pendingDeleteStudentId;
  if (!clientId) return;
  const confirmButton = document.getElementById('confirm-delete-student');
  const cancelButton = document.getElementById('cancel-delete-student');
  confirmButton.disabled = true;
  cancelButton.disabled = true;
  try {
    await window.serverApi.deleteStudent(clientId);
    closeDeleteStudentModal();
    toast('考生考试进度已删除。', 'success');
    await refresh();
  } catch (error) {
    toast(`删除考生失败：${error.message.replace(/^Error invoking remote method '[^']+': Error: /, '')}`, 'danger');
  } finally {
    confirmButton.disabled = false;
    cancelButton.disabled = false;
  }
});

const profileEditModal = document.getElementById('profile-edit-modal');

function normalizedProfileValue(field, value) {
  if (field === 'name') {
    const name = String(value ?? '').replace(/\s/g, '');
    if (!name) throw new Error('姓名不能为空');
    return name;
  }
  const studentId = String(value ?? '').replace(/\s/g, '');
  if (!/^\d{1,2}$/.test(studentId)) throw new Error('学号须为 1～2 位数字');
  return studentId.padStart(2, '0');
}

function positionProfilePopup() {
  if (!activeProfileEdit?.popup || !activeProfileEdit.anchor?.isConnected) return;
  const rect = activeProfileEdit.anchor.getBoundingClientRect();
  activeProfileEdit.popup.style.left = `${rect.left + window.scrollX + rect.width / 2}px`;
  activeProfileEdit.popup.style.top = `${rect.top + window.scrollY - 8}px`;
}

function beginProfileEdit(clientId, field) {
  if (activeProfileEdit || !profileEditModal.classList.contains('hidden')) return;
  const student = latestStudents.find(item => item.clientId === clientId);
  if (!student || (!student.loggedIn && !student.submitted)) return;
  const anchor = document.querySelector(`button[data-profile-client="${CSS.escape(clientId)}"][data-profile-field="${field}"]`)?.closest('.student-profile-field');
  if (!anchor) return;
  const popup = element('div', 'profile-edit-popup');
  const input = element('input', 'profile-edit-input');
  input.type = 'text';
  input.value = String(student[field]);
  if (field === 'studentId') {
    input.inputMode = 'numeric';
    input.maxLength = 2;
  } else input.maxLength = 50;
  popup.style.width = `${Math.max(anchor.getBoundingClientRect().width, field === 'studentId' ? 100 : 140)}px`;
  popup.appendChild(input);
  document.body.appendChild(popup);
  activeProfileEdit = { clientId, field, originalValue: String(student[field]), value: String(student[field]), popup, input, anchor };
  positionProfilePopup();
  input.focus();
  input.select();
}

function removeProfilePopup(edit) {
  edit?.popup?.remove();
}

function appendProfileLine(container, label, value, valueClass) {
  const line = element('div', 'profile-edit-line');
  line.append(
    element('span', 'profile-change-label', label),
    element('span', 'profile-value-colon', '：'),
    element('span', valueClass, String(value)),
  );
  container.appendChild(line);
}

function openProfileEditModal(edit) {
  pendingProfileEdit = edit;
  activeProfileEdit = null;
  removeProfilePopup(edit);
  renderClasses(latestStudents);
  const label = edit.field === 'name' ? '姓名' : '学号';
  document.getElementById('profile-edit-title').textContent = `修改${label}`;
  const lines = document.getElementById('profile-edit-lines');
  lines.replaceChildren();
  appendProfileLine(lines, edit.field === 'name' ? '原姓名' : '原学号', edit.originalValue, 'profile-value-old');
  appendProfileLine(lines, '修改后', edit.value, 'profile-value-new');
  profileModalClosing = false;
  profileEditModal.classList.remove('hidden', 'profile-closing');
  document.querySelector('.app-shell').inert = true;
  document.querySelector('.titlebar').inert = true;
  document.getElementById('cancel-profile-edit').focus();
}

function closeProfileEditModal(restore = true) {
  if (profileEditModal.classList.contains('hidden')) return;
  profileModalClosing = false;
  profileEditModal.classList.add('hidden');
  profileEditModal.classList.remove('profile-closing');
  document.querySelector('.app-shell').inert = false;
  document.querySelector('.titlebar').inert = false;
  pendingProfileEdit = null;
  if (restore) renderClasses(latestStudents);
}

function dismissProfileEditModal() {
  if (profileEditModal.classList.contains('hidden')) return Promise.resolve();
  if (profileModalClosing) return new Promise(resolve => {
    const check = () => {
      if (!profileModalClosing) resolve();
      else setTimeout(check, 25);
    };
    check();
  });
  profileModalClosing = true;
  profileEditModal.classList.add('profile-closing');
  return new Promise(resolve => {
    setTimeout(() => {
      closeProfileEditModal(false);
      resolve();
    }, 200);
  });
}

function finishProfileEdit() {
  const edit = activeProfileEdit;
  if (!edit) return;
  activeProfileEdit = null;
  removeProfilePopup(edit);
  try {
    const value = normalizedProfileValue(edit.field, edit.value);
    if (value === edit.originalValue) {
      renderClasses(latestStudents);
      return;
    }
    openProfileEditModal({ ...edit, value });
  } catch (error) {
    toast(error.message, 'danger');
  }
}

document.addEventListener('input', (event) => {
  if (event.target.matches('.profile-edit-input') && activeProfileEdit) activeProfileEdit.value = event.target.value;
});
document.addEventListener('keydown', (event) => {
  if (!event.target.matches('.profile-edit-input')) return;
  if (event.key === 'Enter') {
    event.preventDefault();
    finishProfileEdit();
  } else if (event.key === 'Escape') {
    event.preventDefault();
    const edit = activeProfileEdit;
    activeProfileEdit = null;
    removeProfilePopup(edit);
  }
});
document.addEventListener('focusout', (event) => {
  if (!event.target.matches('.profile-edit-input')) return;
  const edit = activeProfileEdit;
  setTimeout(() => {
    if (activeProfileEdit === edit) finishProfileEdit();
  }, 0);
});
document.addEventListener('pointerdown', (event) => {
  if (!activeProfileEdit || event.target.closest('.profile-edit-popup')) return;
  finishProfileEdit();
}, true);
window.addEventListener('resize', positionProfilePopup);
document.querySelector('.dashboard').addEventListener('scroll', positionProfilePopup);

const messages = [];
let nextMessageId = 1;
let activeCardMessageId = null;

function updateUnreadCount() {
  document.getElementById('unread-count').textContent = String(messages.filter(message => !message.read).length);
}

function markMessageRead(id) {
  const message = messages.find(item => item.id === id);
  if (!message || message.read) return;
  message.read = true;
  updateUnreadCount();
  if (!document.getElementById('messages-modal').classList.contains('hidden')) renderMessageCenter();
}

function dismissMessageCard() {
  const node = document.getElementById('profile-notification');
  clearTimeout(node.showTimer);
  clearTimeout(node.hideTimer);
  if (node.classList.contains('hidden')) return;
  node.classList.add('leaving');
  node.hideTimer = setTimeout(() => {
    node.classList.add('hidden');
    node.classList.remove('leaving');
    activeCardMessageId = null;
  }, 500);
}

function createMessageContent(message) {
  if (message.details?.kind !== 'login-rejected') return element('div', 'message-card-text', message.text);
  const details = message.details;
  const root = element('div', 'login-rejection-details');
  root.appendChild(element('div', 'rejection-title', message.text));
  const identity = element('div', 'rejection-identity');
  for (const [label, value] of [['班级', details.classId], ['学号', details.studentId], ['姓名', details.name]]) {
    identity.appendChild(element('span', 'rejection-identity-item', `${label}：${value}`));
  }
  root.append(identity, element('div', 'rejection-reason', details.reason));
  for (const [label, info] of [['之前登录', details.previous], ['本次尝试', details.current]]) {
    const row = element('div', 'rejection-attempt-row');
    row.appendChild(element('div', 'rejection-row-label', label));
    const timeLine = element('div', 'rejection-field');
    timeLine.append(element('span', 'rejection-field-label', '登录时间：'), createClockValue(info?.time));
    const ipLine = element('div', 'rejection-field');
    ipLine.append(element('span', 'rejection-field-label', 'IP 地址：'), createIpValue(info?.ip));
    row.append(timeLine, ipLine);
    root.appendChild(row);
  }
  return root;
}

function scheduleCardAutoHide(delay) {
  const node = document.getElementById('profile-notification');
  clearTimeout(node.showTimer);
  node.autoHideStartedAt = Date.now();
  node.autoHideDuration = delay;
  node.showTimer = setTimeout(() => {
    if (node.matches(':hover')) { scheduleCardAutoHide(500); return; }
    dismissMessageCard();
  }, delay);
}

document.getElementById('profile-notification').addEventListener('mouseenter', (event) => {
  clearTimeout(event.currentTarget.showTimer);
});
document.getElementById('profile-notification').addEventListener('mouseleave', (event) => {
  const node = event.currentTarget;
  if (!node.classList.contains('hidden') && !node.classList.contains('leaving')) {
    const remaining = Math.max(300, (node.autoHideDuration || 5000) - (Date.now() - (node.autoHideStartedAt || Date.now())));
    scheduleCardAutoHide(remaining);
  }
});

function showProfileNotification(text, details = null) {
  const message = { id: nextMessageId++, text: String(text), read: false, ...(details ? { details } : {}) };
  messages.push(message);
  updateUnreadCount();
  if (!document.getElementById('messages-modal').classList.contains('hidden')) renderMessageCenter();

  const node = document.getElementById('profile-notification');
  clearTimeout(node.showTimer);
  clearTimeout(node.hideTimer);
  activeCardMessageId = message.id;
  node.replaceChildren();
  node.classList.remove('hidden', 'leaving');
  node.appendChild(createMessageContent(message));
  const closeButton = element('button', 'profile-notification-close');
  closeButton.type = 'button';
  closeButton.setAttribute('aria-label', '关闭消息');
  closeButton.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18"/></svg>';
  closeButton.addEventListener('click', (event) => {
    event.stopPropagation();
    markMessageRead(message.id);
    dismissMessageCard();
  });
  node.appendChild(closeButton);
  scheduleCardAutoHide(5000);
}

function createMessageItem(message) {
  const item = element('div', `message-item ${message.read ? 'read' : 'unread'}`);
  item.dataset.messageId = String(message.id);
  const index = element('span', 'message-index', String(message.id));
  const text = element('div', 'message-text');
  text.appendChild(createMessageContent(message));
  const deleteButton = element('button', 'message-delete');
  deleteButton.type = 'button';
  deleteButton.setAttribute('aria-label', `删除消息 ${message.id}`);
  deleteButton.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 7h16M9 7V4h6v3M7 7l1 14h8l1-14"/></svg>';
  deleteButton.addEventListener('click', (event) => {
    event.stopPropagation();
    const position = messages.findIndex(entry => entry.id === message.id);
    if (position !== -1) messages.splice(position, 1);
    if (activeCardMessageId === message.id) dismissMessageCard();
    updateUnreadCount();
    renderMessageCenter();
  });
  item.append(index, text, deleteButton);
  if (!message.read) {
    item.tabIndex = 0;
    item.addEventListener('click', () => markMessageRead(message.id));
    item.addEventListener('keydown', (event) => {
      if (event.key === 'Enter' || event.key === ' ') {
        event.preventDefault();
        markMessageRead(message.id);
      }
    });
  }
  return item;
}

function renderMessageCenter() {
  const container = document.getElementById('messages-content');
  container.replaceChildren();
  for (const [title, list] of [['未读', messages.filter(message => !message.read)], ['已读', messages.filter(message => message.read)]]) {
    const group = element('section', 'message-group');
    group.dataset.messageGroup = title;
    group.appendChild(element('h3', 'message-group-title', `${title}（${list.length}）`));
    if (!list.length) group.appendChild(element('div', 'message-empty', '暂无消息'));
    else {
      const listNode = element('div', 'message-list');
      for (const message of list) listNode.appendChild(createMessageItem(message));
      group.appendChild(listNode);
    }
    container.appendChild(group);
  }
}

window.serverApi.onLoginRejected((details) => {
  showProfileNotification('已拒绝重复登录。', details);
});

document.getElementById('messages').addEventListener('click', () => {
  renderMessageCenter();
  document.getElementById('messages-modal').classList.remove('hidden');
  document.querySelector('.app-shell').inert = true;
  document.querySelector('.titlebar').inert = true;
  document.getElementById('close-messages-modal').focus();
});
document.getElementById('close-messages-modal').addEventListener('click', () => {
  document.getElementById('messages-modal').classList.add('hidden');
  document.querySelector('.app-shell').inert = false;
  document.querySelector('.titlebar').inert = false;
  document.getElementById('messages').focus();
});

document.getElementById('cancel-profile-edit').addEventListener('click', dismissProfileEditModal);
document.getElementById('confirm-profile-edit').addEventListener('click', async () => {
  const edit = pendingProfileEdit;
  if (!edit) return;
  const confirmButton = document.getElementById('confirm-profile-edit');
  const cancelButton = document.getElementById('cancel-profile-edit');
  confirmButton.disabled = true;
  cancelButton.disabled = true;
  try {
    const result = await window.serverApi.updateStudentProfile(edit.clientId, edit.field, edit.value);
    await dismissProfileEditModal();
    await refresh();
    renderClasses(latestStudents);
    const label = edit.field === 'name' ? '姓名' : '学号';
    showProfileNotification(result.synced ? `${label}修改已同步到客户端` : `${label}修改已保存，将在客户端上线后同步`);
  } catch (error) {
    toast(`修改失败：${error.message.replace(/^Error invoking remote method '[^']+': Error: /, '')}`, 'danger');
  } finally {
    confirmButton.disabled = false;
    cancelButton.disabled = false;
  }
});

const settingsModal = document.getElementById('settings-modal');
const profileSettingInput = document.getElementById('setting-profile-edit');
const statusSettingInput = document.getElementById('setting-student-status');
const progressSettingInput = document.getElementById('setting-detailed-progress');
const timeSettingInput = document.getElementById('setting-time-info');
const ipSettingInput = document.getElementById('setting-ip-info');

function closeSettingsModal() {
  if (settingsModal.classList.contains('hidden')) return;
  settingsModal.classList.add('hidden');
  document.querySelector('.app-shell').inert = false;
  document.querySelector('.titlebar').inert = false;
  document.getElementById('settings').focus();
}

function syncSettingSwitch(button, enabled) {
  button.setAttribute('aria-checked', String(enabled));
}

document.getElementById('settings').addEventListener('click', () => {
  syncSettingSwitch(profileSettingInput, profileEditEnabled);
  syncSettingSwitch(statusSettingInput, studentStatusEnabled);
  syncSettingSwitch(progressSettingInput, detailedProgressEnabled);
  syncSettingSwitch(timeSettingInput, timeInfoEnabled);
  syncSettingSwitch(ipSettingInput, ipInfoEnabled);
  settingsModal.classList.remove('hidden');
  document.querySelector('.app-shell').inert = true;
  document.querySelector('.titlebar').inert = true;
  profileSettingInput.focus();
});
document.getElementById('close-settings').addEventListener('click', closeSettingsModal);
profileSettingInput.addEventListener('click', () => {
  profileEditEnabled = !profileEditEnabled;
  syncSettingSwitch(profileSettingInput, profileEditEnabled);
  localStorage.setItem('server-profile-edit-enabled', String(profileEditEnabled));
  renderClasses(latestStudents);
});
statusSettingInput.addEventListener('click', () => {
  studentStatusEnabled = !studentStatusEnabled;
  syncSettingSwitch(statusSettingInput, studentStatusEnabled);
  localStorage.setItem('server-student-status-enabled', String(studentStatusEnabled));
  renderClasses(latestStudents);
});
progressSettingInput.addEventListener('click', () => {
  detailedProgressEnabled = !detailedProgressEnabled;
  syncSettingSwitch(progressSettingInput, detailedProgressEnabled);
  localStorage.setItem('server-detailed-progress-enabled', String(detailedProgressEnabled));
  renderClasses(latestStudents);
});
timeSettingInput.addEventListener('click', () => {
  timeInfoEnabled = !timeInfoEnabled;
  syncSettingSwitch(timeSettingInput, timeInfoEnabled);
  localStorage.setItem('server-time-info-enabled', String(timeInfoEnabled));
  renderClasses(latestStudents);
});
ipSettingInput.addEventListener('click', () => {
  ipInfoEnabled = !ipInfoEnabled;
  syncSettingSwitch(ipSettingInput, ipInfoEnabled);
  localStorage.setItem('server-ip-info-enabled', String(ipInfoEnabled));
  renderClasses(latestStudents);
});

function renderInternetStatus(connected) {
  const status = document.getElementById('internet-status');
  const label = connected ? '外网已连接' : '外网已断开';
  status.className = connected ? 'success' : 'danger';
  status.title = label;
  status.setAttribute('aria-label', label);
}
window.serverApi.onInternetStatus(renderInternetStatus);
window.serverApi.internetStatus().then((connected) => {
  if (connected !== null) renderInternetStatus(connected);
}).catch(() => {});

const startupRecoveryModal = document.getElementById('startup-recovery-modal');

function closeStartupRecovery() {
  startupRecoveryModal.classList.add('hidden');
  document.querySelector('.app-shell').inert = false;
  document.querySelector('.titlebar').inert = false;
  document.getElementById('import-paper').focus();
}

function openStartupRecovery() {
  document.querySelector('.app-shell').inert = true;
  document.querySelector('.titlebar').inert = true;
  startupRecoveryModal.classList.remove('hidden');
  document.getElementById('restore-previous-exam').focus();
}

document.getElementById('restore-previous-exam').addEventListener('click', async () => {
  const yes = document.getElementById('restore-previous-exam');
  const no = document.getElementById('discard-previous-exam');
  yes.disabled = true;
  no.disabled = true;
  try {
    await window.serverApi.restoreExam();
    closeStartupRecovery();
    toast('已恢复上次考试。', 'success');
    await refresh();
  } catch (error) {
    toast(`恢复考试失败：${error.message.replace(/^Error invoking remote method '[^']+': Error: /, '')}`, 'danger');
  } finally {
    yes.disabled = false;
    no.disabled = false;
  }
});
document.getElementById('discard-previous-exam').addEventListener('click', async () => {
  const yes = document.getElementById('restore-previous-exam');
  const no = document.getElementById('discard-previous-exam');
  yes.disabled = true;
  no.disabled = true;
  try {
    await window.serverApi.deletePaper();
    closeStartupRecovery();
    toast('已放弃上次考试，当前未导入试卷。', 'success');
    await refresh();
  } catch (error) {
    toast(`放弃上次考试失败：${error.message.replace(/^Error invoking remote method '[^']+': Error: /, '')}`, 'danger');
  } finally {
    yes.disabled = false;
    no.disabled = false;
  }
});
window.serverApi.startupState().then((state) => {
  if (state.showRecovery) openStartupRecovery();
}).catch(() => {});
document.addEventListener('keydown', (event) => {
  const messagesModal = document.getElementById('messages-modal');
  const activeModal = [deleteModal, deleteStudentModal, profileEditModal, resetModal, settingsModal, messagesModal, closeExamModal, startupRecoveryModal].find(modal => !modal.classList.contains('hidden'));
  if (!activeModal) return;
  if ([resetModal, deleteModal, deleteStudentModal, profileEditModal, settingsModal, messagesModal, closeExamModal].includes(activeModal) && event.key === 'Escape') {
    event.preventDefault();
    if (activeModal === messagesModal) document.getElementById('close-messages-modal').click();
    else if (activeModal === settingsModal) closeSettingsModal();
    else if (activeModal === resetModal) closeResetModal();
    else if (activeModal === closeExamModal) closeCloseExamModal();
    else if (activeModal === deleteStudentModal) closeDeleteStudentModal();
    else if (activeModal === profileEditModal) dismissProfileEditModal();
    else closeDeleteModal();
    return;
  }
  if (event.key !== 'Tab') return;
  const buttons = [...activeModal.querySelectorAll('button:not(:disabled)')];
  const first = buttons[0];
  const last = buttons[buttons.length - 1];
  if (event.shiftKey && document.activeElement === first) {
    event.preventDefault();
    last.focus();
  } else if (!event.shiftKey && document.activeElement === last) {
    event.preventDefault();
    first.focus();
  }
});
window.serverApi.onUpdated(refresh);
refresh();
setInterval(refresh, 1000);
