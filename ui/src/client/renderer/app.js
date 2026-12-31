const screens = ['connect-screen', 'login-screen', 'exam-screen'];
const answers = {};
const navNumberButtons = new Map();
let currentPaper = null;
let currentStudent = null;
let connected = false;
let paperLoading = false;
let submitting = false;
let examInterrupted = false;
let submissionChecking = false;
let submissionBlocked = false;
let submissionCheckTimer;
let submissionCheckVersion = 0;
let paperRetryTimer;
let pendingIdentityLogin = null;
const recoveryModal = document.getElementById('recovery-modal');
const submitModal = document.getElementById('submit-modal');
const identityModal = document.getElementById('identity-modal');

function showScreen(id) {
  for (const screen of screens) document.getElementById(screen).classList.toggle('hidden', screen !== id);
  const titleNode = document.getElementById('titlebar-paper-name');
  const showTitle = id === 'exam-screen' && Boolean(currentPaper);
  titleNode.classList.toggle('hidden', !showTitle);
  if (showTitle) titleNode.textContent = (currentPaper.paperName || currentPaper.title || '').replace(/\.(md|markdown)$/i, '');
}

function renderExamStudentInfo() {
  if (!currentStudent) return;
  document.getElementById('exam-class-id').textContent = currentStudent.classId;
  document.getElementById('exam-name').textContent = currentStudent.name;
  document.getElementById('exam-student-id').textContent = currentStudent.studentId;
}

function toast(message) {
  const element = document.getElementById('toast');
  element.textContent = message;
  element.classList.remove('hidden');
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => element.classList.add('hidden'), 4500);
}

function cleanValue(input) {
  const clean = input.value.replace(/\s/g, '');
  if (input.value !== clean) input.value = clean;
  return clean;
}

function loginInputValid() {
  return /^\d{4}$/.test(document.getElementById('class-id').value)
    && document.getElementById('student-name').value.length > 0
    && /^\d{1,2}$/.test(document.getElementById('student-id').value);
}

function loginReady() {
  const ready = connected && loginInputValid() && Boolean(currentPaper?.sections?.length)
    && !submissionChecking && !submissionBlocked;
  document.getElementById('login-button').disabled = !ready;
}

function clearSubmissionStatus() {
  submissionCheckVersion += 1;
  clearTimeout(submissionCheckTimer);
  submissionChecking = false;
  submissionBlocked = false;
  document.getElementById('submission-warning').textContent = '';
  loginReady();
}

function checkSubmissionStatus() {
  const version = ++submissionCheckVersion;
  clearTimeout(submissionCheckTimer);
  submissionBlocked = false;
  document.getElementById('submission-warning').textContent = '';
  if (!connected || !currentPaper?.sections?.length || !loginInputValid()) {
    submissionChecking = false;
    loginReady();
    return;
  }
  submissionChecking = true;
  loginReady();
  const examId = currentPaper.examId;
  const student = {
    classId: document.getElementById('class-id').value,
    name: document.getElementById('student-name').value,
    studentId: document.getElementById('student-id').value.padStart(2, '0'),
  };
  submissionCheckTimer = setTimeout(async () => {
    try {
      const status = await window.examApi.submissionStatus(student);
      if (version !== submissionCheckVersion || currentPaper?.examId !== examId) return;
      submissionBlocked = Boolean(status.submitted);
      document.getElementById('submission-warning').textContent = submissionBlocked ? '你已提交本场考试，不可重考' : '';
    } catch {
      if (version === submissionCheckVersion) {
        submissionBlocked = false;
        document.getElementById('submission-warning').textContent = '';
      }
    } finally {
      if (version === submissionCheckVersion) {
        submissionChecking = false;
        loginReady();
      }
    }
  }, 200);
}

async function loadPaper() {
  if (!connected || paperLoading || currentStudent || currentPaper) return;
  paperLoading = true;
  const status = document.getElementById('paper-status');
  const row = status.parentElement;
  status.textContent = '试卷读取中';
  row.className = 'paper-status-row';
  try {
    currentPaper = await window.examApi.paper();
    const paperName = currentPaper.paperName || currentPaper.title;
    status.textContent = paperName.replace(/\.md$/i, '');
    row.className = 'paper-status-row ready';
    clearTimeout(paperRetryTimer);
  } catch {
    currentPaper = null;
    status.textContent = '试卷读取中';
    row.className = 'paper-status-row error';
    clearTimeout(paperRetryTimer);
    paperRetryTimer = setTimeout(loadPaper, 1000);
  } finally {
    paperLoading = false;
    checkSubmissionStatus();
  }
}

function openRecoveryModal() {
  if (!recoveryModal.classList.contains('hidden')) return;
  document.getElementById('exam-screen').inert = true;
  document.querySelector('.titlebar').inert = true;
  recoveryModal.classList.remove('hidden');
  const resumeButton = document.getElementById('resume-exam');
  resumeButton.disabled = !connected;
  resumeButton.focus();
}

function closeRecoveryModal() {
  recoveryModal.classList.add('hidden');
  document.getElementById('exam-screen').inert = false;
  document.querySelector('.titlebar').inert = false;
}

function openSubmitModal() {
  if (submitting || document.getElementById('submit-button').disabled) return;
  document.getElementById('exam-screen').inert = true;
  document.querySelector('.titlebar').inert = true;
  submitModal.classList.remove('hidden');
  document.getElementById('confirm-submit').focus();
}

function closeSubmitModal() {
  submitModal.classList.add('hidden');
  document.getElementById('exam-screen').inert = false;
  document.querySelector('.titlebar').inert = false;
}

function openIdentityModal(conflict, value) {
  const warnings = {
    studentId: '此学号已被人使用，如继续登录，则按照姓名排序',
    name: '此姓名已被人使用，如继续登录，则按照学号排序',
    both: '此学号和姓名都已被人使用，如继续登录，则按照登录时间排序',
  };
  pendingIdentityLogin = value;
  document.getElementById('identity-warning').textContent = warnings[conflict];
  document.getElementById('login-screen').inert = true;
  document.querySelector('.titlebar').inert = true;
  identityModal.classList.remove('hidden');
  document.getElementById('confirm-identity').focus();
}

function closeIdentityModal() {
  identityModal.classList.add('hidden');
  pendingIdentityLogin = null;
  document.getElementById('login-screen').inert = false;
  document.querySelector('.titlebar').inert = false;
}

function connectionChanged(state) {
  const wasConnected = connected;
  connected = state.connected;
  if (!connected && !identityModal.classList.contains('hidden')) closeIdentityModal();
  if (!connected && currentStudent && !submitting) examInterrupted = true;
  if (connected) {
    if (!currentStudent) showScreen('login-screen');
    else if (examInterrupted && !submitting) openRecoveryModal();
    if (!wasConnected) loadPaper();
  } else if (!currentStudent) {
    currentPaper = null;
    showScreen('connect-screen');
  } else {
    document.getElementById('resume-exam').disabled = true;
  }
  if (currentStudent) {
    clearSubmissionStatus();
    updateProgress();
  } else if (wasConnected !== connected) checkSubmissionStatus();
  else loginReady();
}

for (const input of document.querySelectorAll('#login-form input')) {
  input.addEventListener('input', () => { cleanValue(input); checkSubmissionStatus(); });
}

function loginFormValue() {
  return {
    classId: document.getElementById('class-id').value,
    name: document.getElementById('student-name').value,
    studentId: document.getElementById('student-id').value.padStart(2, '0'),
  };
}

async function attemptLogin(value, confirmDuplicate = false) {
  if (submissionBlocked || submissionChecking) return;
  const button = document.getElementById('login-button');
  const errorElement = document.getElementById('login-error');
  button.disabled = true;
  errorElement.textContent = '';
  errorElement.classList.remove('rejected');
  try {
    if (!confirmDuplicate) {
      const check = await window.examApi.identityCheck(value);
      if (check.conflict && check.conflict !== 'both') {
        openIdentityModal(check.conflict, value);
        return;
      }
    }
    const result = await window.examApi.login({ ...value, confirmDuplicate });
    currentStudent = result.student;
    currentPaper = result.paper;
    renderExamStudentInfo();
    renderExam();
    showScreen('exam-screen');
  } catch (error) {
    const message = error.message
      .replace(/^Error invoking remote method '[^']+': Error: /, '')
      .replace(/^HTTP \d+:\s*/, '');
    if (message.includes('已提交')) {
      submissionBlocked = true;
      errorElement.textContent = '';
      document.getElementById('submission-warning').textContent = '你已提交本场考试，不可重考';
    } else {
      errorElement.classList.add('rejected');
      errorElement.textContent = message;
    }
  } finally {
    loginReady();
  }
}

document.getElementById('login-form').addEventListener('submit', async (event) => {
  event.preventDefault();
  await attemptLogin(loginFormValue());
});

document.getElementById('cancel-identity').addEventListener('click', () => {
  closeIdentityModal();
  document.getElementById('login-button').focus();
});

document.getElementById('confirm-identity').addEventListener('click', async () => {
  const value = pendingIdentityLogin;
  closeIdentityModal();
  if (value) await attemptLogin(value, true);
});

function appendInline(container, text) {
  const expression = /(\*\*[^*]+\*\*|`[^`]+`)/g;
  for (const part of text.split(expression)) {
    if (part.startsWith('**') && part.endsWith('**')) {
      const strong = document.createElement('strong');
      strong.textContent = part.slice(2, -2);
      container.appendChild(strong);
    } else if (part.startsWith('`') && part.endsWith('`')) {
      const code = document.createElement('code');
      code.textContent = part.slice(1, -1);
      container.appendChild(code);
    } else container.appendChild(document.createTextNode(part));
  }
}

function appendQuestionText(container, text, blanks) {
  let blankIndex = 0;
  const blankPattern = /(（[^（）]*）|\([^()]*\)|_{2,})/g;
  const blankCheck = /^(（[^（）]*）|\([^()]*\)|_{2,})$/;
  const appendParts = (target, content, isCode) => {
    for (const part of content.split(blankPattern)) {
      if (!part) continue;
      if (blanks && blankCheck.test(part)) {
        const token = document.createElement('span');
        token.className = 'blank-token';
        token.textContent = `[空 ${++blankIndex}]`;
        target.appendChild(token);
      } else if (isCode) target.appendChild(document.createTextNode(part));
      else appendInline(container, part);
    }
  };
  const lines = text.split('\n');
  lines.forEach((line, lineIndex) => {
    if (lineIndex) container.appendChild(document.createElement('br'));
    for (const segment of line.split(/(`[^`]+`)/g)) {
      if (!segment) continue;
      if (segment.startsWith('`') && segment.endsWith('`') && segment.length > 2) {
        const code = document.createElement('code');
        appendParts(code, segment.slice(1, -1), true);
        container.appendChild(code);
      } else appendParts(container, segment, false);
    }
  });
}

function element(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function renderExam() {
  const content = document.getElementById('exam-content');
  const navigation = document.getElementById('question-navigation');
  content.replaceChildren();
  navigation.replaceChildren();
  navNumberButtons.clear();
  navigation.classList.remove('hidden');
  const container = element('div', 'paper-container');
  for (const section of currentPaper.sections) {
    const sectionElement = element('section', 'question-section');
    sectionElement.id = `section-${section.key}`;
    const heading = element('div', 'section-heading');
    const perScore = section.questions[0]?.score || 0;
    const sectionScore = section.questions.reduce((sum, question) => sum + question.score, 0);
    const sectionInfo = element('span', 'section-info');
    sectionInfo.append(
      document.createTextNode('共'),
      element('span', 'section-info-number', String(section.questions.length)),
      document.createTextNode('题，每题'),
      element('span', 'section-info-number', String(perScore)),
      document.createTextNode('分，共'),
      element('span', 'section-info-number', String(sectionScore)),
      document.createTextNode('分'),
    );
    heading.append(element('h2', '', section.label), sectionInfo);
    const navItem = element('div', 'question-nav-item');
    const navigationButton = element('button', 'question-nav-button', section.label);
    navigationButton.type = 'button';
    navigationButton.addEventListener('click', () => {
      sectionElement.scrollIntoView({ behavior: 'smooth', block: 'start' });
    });
    const numberCluster = element('div', 'nav-question-numbers');
    for (const question of section.questions) {
      const numberButton = element('button', 'nav-question-number', String(question.number));
      numberButton.type = 'button';
      numberButton.setAttribute('aria-label', `第 ${question.number} 题`);
      numberButton.addEventListener('click', () => {
        document.getElementById(`card-${question.id}`)?.scrollIntoView({ behavior: 'smooth', block: 'center' });
      });
      navNumberButtons.set(question.id, numberButton);
      numberCluster.appendChild(numberButton);
    }
    navItem.append(navigationButton, numberCluster);
    navigation.appendChild(navItem);
    sectionElement.appendChild(heading);
    for (const question of section.questions) {
      answers[question.id] = initialAnswer(question);
      sectionElement.appendChild(renderQuestion(section, question));
    }
    container.appendChild(sectionElement);
  }
  content.appendChild(container);
  const restored = restoreAnswers();
  updateProgress();
  if (restored) toast('已恢复上次未提交的答题内容');
}

function initialAnswer(question) {
  if (['blank', 'essay'].includes(question.type)) return Array(question.blankCount).fill('');
  if (question.type === 'multiple') return [];
  return '';
}

function answerStorageKey(student = currentStudent) {
  return `exam-answers:${student.classId}:${student.name}:${student.studentId}`;
}

function saveAnswers() {
  if (!currentStudent || !currentPaper || submitting) return;
  localStorage.setItem(answerStorageKey(), JSON.stringify({
    paper: JSON.stringify(currentPaper),
    answers,
  }));
}

function restoreAnswers() {
  let saved;
  try {
    saved = JSON.parse(localStorage.getItem(answerStorageKey()) || 'null');
  } catch {}
  if (!saved || saved.paper !== JSON.stringify(currentPaper) || !saved.answers) return false;
  let restored = false;
  for (const section of currentPaper.sections) {
    for (const question of section.questions) {
      const value = saved.answers[question.id];
      if (value === undefined || value === null) continue;
      if (['blank', 'essay'].includes(question.type)) {
        if (!Array.isArray(value) || value.length !== question.blankCount) continue;
        answers[question.id] = value.map((item) => String(item));
        const inputs = document.querySelectorAll(`#card-${question.id} ${question.type === 'blank' ? 'input' : 'textarea'}`);
        inputs.forEach((input, index) => { input.value = answers[question.id][index] || ''; });
      } else if (question.type === 'multiple') {
        if (!Array.isArray(value)) continue;
        answers[question.id] = value.map(String);
        for (const input of document.getElementsByName(question.id)) input.checked = answers[question.id].includes(input.value);
      } else {
        answers[question.id] = String(value);
        if (['single'].includes(question.type)) {
          for (const input of document.getElementsByName(question.id)) input.checked = input.value === answers[question.id];
        } else if (question.type === 'judge') {
          for (const button of document.querySelectorAll(`#card-${question.id} .judge-button`)) {
            const selected = button.textContent === answers[question.id];
            button.classList.toggle('selected', selected);
            button.setAttribute('aria-pressed', String(selected));
          }
        }
      }
      if (isAnswered(question)) restored = true;
    }
  }
  return restored;
}

function renderQuestion(section, question) {
  const card = element('article', 'question-card');
  card.id = `card-${question.id}`;
  const top = element('div', 'question-topline');
  const number = element('span', 'question-number');
  number.append(element('span', 'question-number-value', String(question.number)));
  top.append(number);
  card.appendChild(top);
  const body = element('div', 'question-body');
  const stem = element('div', 'question-text');
  appendQuestionText(stem, question.text, ['blank', 'essay'].includes(question.type));
  body.appendChild(stem);

  if (['single', 'multiple'].includes(question.type)) {
    const options = element('div', 'options');
    for (const option of question.options) {
      const label = element('label', 'option');
      const input = document.createElement('input');
      input.type = question.type === 'single' ? 'radio' : 'checkbox';
      input.name = question.id;
      input.value = option.key;
      input.addEventListener('change', () => {
        if (question.type === 'single') answers[question.id] = option.key;
        else answers[question.id] = [...options.querySelectorAll('input:checked')].map((item) => item.value);
        updateProgress();
      });
      const optionText = element('span', 'option-text');
      appendInline(optionText, option.text);
      label.append(input, element('span', 'option-key', option.key), optionText);
      options.appendChild(label);
    }
    body.appendChild(options);
  } else if (question.type === 'judge') {
    const group = element('div', 'judge-options');
    for (const value of ['对', '错']) {
      const button = element('button', 'judge-button', value);
      button.type = 'button';
      button.setAttribute('aria-pressed', 'false');
      button.addEventListener('click', () => {
        answers[question.id] = value;
        for (const item of group.children) {
          const selected = item === button;
          item.classList.toggle('selected', selected);
          item.setAttribute('aria-pressed', String(selected));
        }
        updateProgress();
      });
      group.appendChild(button);
    }
    body.appendChild(group);
  } else {
    const group = element('div', question.type === 'blank' ? 'blank-fields' : 'essay-fields');
    for (let index = 0; index < question.blankCount; index++) {
      const field = element('div', question.type === 'blank' ? 'blank-field' : 'essay-field');
      const input = document.createElement(question.type === 'blank' ? 'input' : 'textarea');
      if (question.type === 'blank') input.type = 'text';
      input.placeholder = question.type === 'blank' ? '请输入答案' : '请输入简答内容';
      input.addEventListener('input', () => {
        answers[question.id][index] = input.value;
        updateProgress();
      });
      if (question.type === 'blank') {
        const label = element('label', '');
        if (question.blankCount > 1) {
          label.append(document.createTextNode('第'), element('span', 'blank-label-number', String(index + 1)), document.createTextNode('空'));
        } else label.textContent = '作答区';
        field.appendChild(label);
      }
      field.appendChild(input);
      group.appendChild(field);
    }
    body.appendChild(group);
  }
  card.appendChild(body);
  return card;
}

function isAnswered(question) {
  const answer = answers[question.id];
  if (['blank', 'essay'].includes(question.type)) return answer.every((value) => value.trim().length > 0);
  if (question.type === 'multiple') return answer.length > 0;
  return String(answer).length > 0;
}

function updateProgress() {
  if (!currentPaper) return;
  let answered = 0;
  let total = 0;
  const progress = {};
  for (const section of currentPaper.sections) {
    const flags = section.questions.map((question) => isAnswered(question));
    const sectionAnswered = flags.filter(Boolean).length;
    progress[section.key] = { answered: sectionAnswered, total: section.questions.length, flags };
    answered += sectionAnswered;
    total += section.questions.length;
    for (const question of section.questions) {
      const answeredQuestion = isAnswered(question);
      document.getElementById(`card-${question.id}`)?.classList.toggle('is-answered', answeredQuestion);
      navNumberButtons.get(question.id)?.classList.toggle('is-answered', answeredQuestion);
    }
  }
  document.getElementById('submit-button').disabled = !connected || answered !== total || submitting;
  saveAnswers();
  window.examApi.progress(progress);
}

document.getElementById('resume-exam').addEventListener('click', () => {
  if (!connected) return;
  examInterrupted = false;
  closeRecoveryModal();
  updateProgress();
  toast('已恢复之前的考试和答题内容');
});

document.getElementById('reset-recovery').addEventListener('click', () => {
  localStorage.removeItem(answerStorageKey());
  for (const key of Object.keys(answers)) delete answers[key];
  examInterrupted = false;
  renderExam();
  document.getElementById('exam-content').scrollTop = 0;
  closeRecoveryModal();
  toast('本次考试已重置，请重新作答');
});

document.addEventListener('keydown', (event) => {
  const activeModal = !submitModal.classList.contains('hidden')
    ? submitModal
    : (!identityModal.classList.contains('hidden')
      ? identityModal
      : (!recoveryModal.classList.contains('hidden') ? recoveryModal : null));
  if (!activeModal) return;
  if (event.key === 'Escape' && [submitModal, identityModal].includes(activeModal)) {
    event.preventDefault();
    if (activeModal === submitModal) {
      closeSubmitModal();
      document.getElementById('submit-button').focus();
    } else {
      closeIdentityModal();
      document.getElementById('login-button').focus();
    }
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

document.getElementById('submit-button').addEventListener('click', openSubmitModal);
document.getElementById('cancel-submit').addEventListener('click', () => {
  closeSubmitModal();
  document.getElementById('submit-button').focus();
});

document.getElementById('confirm-submit').addEventListener('click', async () => {
  if (submitting) return;
  closeSubmitModal();
  submitting = true;
  const button = document.getElementById('submit-button');
  button.disabled = true;
  button.textContent = '正在提交…';
  try {
    await window.examApi.submit(answers);
    localStorage.removeItem(answerStorageKey());
    document.getElementById('exam-content').classList.add('hidden');
    document.getElementById('question-navigation').classList.add('hidden');
    document.getElementById('exam-side-panel').classList.add('hidden');
    document.getElementById('submit-success').classList.remove('hidden');
    document.getElementById('return-login').focus();
  } catch (error) {
    toast(error.message.replace(/^Error invoking remote method '[^']+': Error: /, ''));
    submitting = false;
    button.textContent = '提交试卷';
    updateProgress();
  }
});

function resetExamView() {
  examInterrupted = false;
  closeRecoveryModal();
  closeSubmitModal();
  closeIdentityModal();
  currentStudent = null;
  currentPaper = null;
  submitting = false;
  clearSubmissionStatus();
  for (const key of Object.keys(answers)) delete answers[key];
  document.getElementById('exam-content').classList.remove('hidden');
  document.getElementById('exam-side-panel').classList.remove('hidden');
  document.getElementById('submit-success').classList.add('hidden');
  const button = document.getElementById('submit-button');
  button.textContent = '提交试卷';
  button.disabled = true;
  document.getElementById('return-login').disabled = false;
}

document.getElementById('return-login').addEventListener('click', async () => {
  document.getElementById('return-login').disabled = true;
  await window.examApi.logout();
  resetExamView();
  document.getElementById('login-form').reset();
  document.getElementById('login-error').textContent = '';
  showScreen(connected ? 'login-screen' : 'connect-screen');
  loadPaper();
});

document.getElementById('exit-exam').addEventListener('click', () => {
  window.examApi.exit();
});

function showProfileNotification(change) {
  const node = document.getElementById('profile-notification');
  clearTimeout(node.showTimer);
  clearTimeout(node.hideTimer);
  node.classList.remove('hidden', 'leaving');
  node.replaceChildren();
  const label = change.field === 'name' ? '姓名' : '学号';
  node.appendChild(element('div', 'profile-notification-title', `${label}已被修改`));
  for (const [caption, value, valueClass] of [['原' + label, change.oldValue, 'profile-value-old'], ['修改后', change.newValue, 'profile-value-new']]) {
    const line = element('div', 'profile-notification-line');
    line.append(element('span', '', caption), element('span', 'profile-value-colon', '：'), element('span', valueClass, String(value)));
    node.appendChild(line);
  }
  node.showTimer = setTimeout(() => {
    node.classList.add('leaving');
    node.hideTimer = setTimeout(() => node.classList.add('hidden'), 500);
  }, 5000);
}

window.examApi.onStudentUpdated((info) => {
  if (!currentStudent || !info?.student) return;
  const oldKey = answerStorageKey(currentStudent);
  const savedAnswers = localStorage.getItem(oldKey);
  currentStudent = { ...currentStudent, ...info.student };
  renderExamStudentInfo();
  if (savedAnswers !== null) {
    localStorage.setItem(answerStorageKey(currentStudent), savedAnswers);
    localStorage.removeItem(oldKey);
  }
  for (const change of info.changes || []) showProfileNotification(change);
});
window.examApi.onExamReset(() => {
  resetExamView();
  showScreen(connected ? 'login-screen' : 'connect-screen');
  loadPaper();
  toast('服务端已导入新试卷，请重新登录本场考试');
});
window.examApi.onForceLogout((info) => {
  const student = info?.student || currentStudent;
  if (student) localStorage.removeItem(answerStorageKey(student));
  resetExamView();
  document.getElementById('login-form').reset();
  document.getElementById('login-error').textContent = '';
  showScreen(connected ? 'login-screen' : 'connect-screen');
  loadPaper();
  toast('考试进度已删除，请重新登录');
});
window.examApi.onConnection(connectionChanged);
window.examApi.connection().then(connectionChanged);
