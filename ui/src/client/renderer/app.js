const screens = ['connect-screen', 'login-screen', 'exam-screen'];
const answers = {};
const navNumberButtons = new Map();
let currentPaper = null;
let currentStudent = null;
let connected = false;
let paperLoading = false;
let submitting = false;
let submissionChecking = false;
let submissionBlocked = false;
let idMismatchBlocked = false;
let loginRejectedBlocked = false;
let loginFormTouched = false;
let paperRetryTimer;
let pendingIdentityLogin = null;
const submitModal = document.getElementById('submit-modal');
const identityModal = document.getElementById('identity-modal');
const closeExamModal = document.getElementById('close-exam-modal');

function setText(el, text) {
  if (el.textContent !== text) el.textContent = text;
}

function showScreen(id) {
  for (const screen of screens) {
    const el = document.getElementById(screen);
    const hide = screen !== id;
    if (el.classList.contains('hidden') !== hide) el.classList.toggle('hidden', hide);
  }
  const titleNode = document.getElementById('titlebar-paper-name');
  const showTitle = id === 'exam-screen' && Boolean(currentPaper);
  if (titleNode.classList.contains('hidden') !== !showTitle) titleNode.classList.toggle('hidden', !showTitle);
  if (showTitle) setText(titleNode, (currentPaper.paperName || currentPaper.title || '').replace(/\.(md|markdown)$/i, ''));
}

function renderExamStudentInfo() {
  if (!currentStudent) return;
  document.getElementById('exam-class-id').textContent = currentStudent.classId;
  document.getElementById('exam-name').textContent = currentStudent.name;
  document.getElementById('exam-student-id').textContent = currentStudent.studentId;
}

const toastElement = document.getElementById('toast');
const toastTextElement = document.getElementById('toast-text');
const toastCloseButton = document.getElementById('toast-close');
let toastRemainingMs = 10000;
let toastStartedAt = 0;

function hideToast() {
  clearTimeout(toastElement.timer);
  toastElement.timer = null;
  toastElement.classList.add('hidden');
}

function startToastTimer(ms) {
  clearTimeout(toastElement.timer);
  toastRemainingMs = ms;
  toastStartedAt = Date.now();
  toastElement.timer = setTimeout(hideToast, ms);
}

function toast(message, tone = '') {
  setText(toastTextElement, message);
  toastElement.classList.toggle('toast-danger', tone === 'danger');
  toastElement.classList.toggle('toast-success', tone === 'success');
  toastElement.classList.remove('hidden');
  startToastTimer(10000);
}

toastCloseButton.addEventListener('click', hideToast);
toastElement.addEventListener('mouseenter', () => {
  if (toastElement.classList.contains('hidden') || !toastElement.timer) return;
  clearTimeout(toastElement.timer);
  toastElement.timer = null;
  toastRemainingMs = Math.max(0, toastRemainingMs - (Date.now() - toastStartedAt));
});
toastElement.addEventListener('mouseleave', () => {
  if (toastElement.classList.contains('hidden') || toastElement.timer) return;
  startToastTimer(toastRemainingMs > 0 ? toastRemainingMs : 1000);
});

function cleanLoginInputValue(id) {
  return document.getElementById(id).value.replace(/\s/g, '');
}

function loginInputValid() {
  return /^\d{4}$/.test(cleanLoginInputValue('class-id'))
    && cleanLoginInputValue('student-name').length > 0
    && /^\d{1,2}$/.test(cleanLoginInputValue('student-id'));
}

function loginReady() {
  const ready = connected && loginInputValid() && Boolean(currentPaper?.sections?.length)
    && !submissionChecking && !submissionBlocked && !idMismatchBlocked && !loginRejectedBlocked;
  const button = document.getElementById('login-button');
  if (button.disabled !== !ready) button.disabled = !ready;
}

function loginFormatHint() {
  if (!loginFormTouched || loginInputValid()) return '';
  const classId = cleanLoginInputValue('class-id');
  const name = cleanLoginInputValue('student-name');
  const studentId = cleanLoginInputValue('student-id');
  if (!/^\d{4}$/.test(classId)) return classId ? '班级须为 4 位数字' : '请填写班级';
  if (!name) return '请填写姓名';
  if (!/^\d{1,2}$/.test(studentId)) return studentId ? '学号须为 1～2 位数字' : '请填写学号';
  return '';
}

function formatFormErrorText(text) {
  const comma = /[，,]/.exec(text);
  if (comma && text.slice(comma.index + 1).trim()) {
    return text.slice(0, comma.index + 1) + '\n' + text.slice(comma.index + 1).trimStart();
  }
  return text;
}

function setLoginErrorText(text, rejected = false) {
  const errorElement = document.getElementById('login-error');
  if (errorElement.dataset.mismatchKey) delete errorElement.dataset.mismatchKey;
  setText(errorElement, text);
  if (errorElement.classList.contains('rejected') !== rejected) {
    errorElement.classList.toggle('rejected', rejected);
  }
}

function renderStudentIdMismatchError(studentId) {
  const errorElement = document.getElementById('login-error');
  if (errorElement.dataset.mismatchKey === studentId) return;
  errorElement.dataset.mismatchKey = studentId;
  if (!errorElement.classList.contains('rejected')) errorElement.classList.add('rejected');
  errorElement.replaceChildren(
    document.createTextNode('学号'),
    element('span', 'login-error-student-id', studentId),
    document.createTextNode(formatFormErrorText('已被使用，如有疑问可联系监考老师。')),
  );
}

let compositionActive = false;

function createLoginValidator() {
  let timer = null;
  let version = 0;
  const run = async (runVersion) => {
    if (runVersion !== version) return;
    if (compositionActive) {
      submissionChecking = false;
      schedule(500);
      return;
    }
    const examId = currentPaper?.examId;
    const hint = loginFormatHint();
    if (hint || !connected || !examId || !loginInputValid()) {
      submissionBlocked = false;
      idMismatchBlocked = false;
      loginRejectedBlocked = false;
      setWarningText('');
      setLoginErrorText(formatFormErrorText(hint));
      loginReady();
      return;
    }
    const student = loginFormValue();
    try {
      const [status, check] = await Promise.all([
        window.examApi.submissionStatus(student),
        window.examApi.identityCheck(student),
      ]);
      if (runVersion !== version || currentPaper?.examId !== examId || compositionActive) {
        if (runVersion === version && compositionActive) {
          submissionChecking = false;
          schedule(500);
        }
        return;
      }
      submissionBlocked = Boolean(status.submitted);
      idMismatchBlocked = Boolean(check.mismatch);
      loginRejectedBlocked = Boolean(check.rejection);
      if (submissionBlocked) {
        loginRejectedBlocked = false;
        setWarningText(formatFormErrorText('你已提交本场考试，不可重考'));
        setLoginErrorText('');
      } else if (loginRejectedBlocked) {
        idMismatchBlocked = false;
        setWarningText('');
        setLoginErrorText(formatFormErrorText(check.rejection), true);
      } else if (idMismatchBlocked) {
        setWarningText('');
        renderStudentIdMismatchError(student.studentId);
      } else {
        setWarningText('');
        setLoginErrorText('');
      }
    } catch {
      if (runVersion !== version || compositionActive) return;
      submissionBlocked = false;
      idMismatchBlocked = false;
      loginRejectedBlocked = false;
      setWarningText('');
      setLoginErrorText(formatFormErrorText(loginFormatHint()));
    } finally {
      if (runVersion === version && !compositionActive) {
        submissionChecking = false;
        loginReady();
      }
    }
  };
  function schedule(delay = 500) {
    version += 1;
    const currentVersion = version;
    clearTimeout(timer);
    submissionBlocked = false;
    idMismatchBlocked = false;
    loginRejectedBlocked = false;
    submissionChecking = true;
    if (!compositionActive) {
      setWarningText('');
      setLoginErrorText('');
      loginReady();
    }
    timer = setTimeout(() => run(currentVersion), Math.max(0, delay));
  }
  return {
    schedule,
    cancel() {
      version += 1;
      clearTimeout(timer);
      timer = null;
      submissionChecking = false;
    },
  };
}

const loginValidator = createLoginValidator();

function setWarningText(text) {
  setText(document.getElementById('submission-warning'), text);
}

function clearSubmissionStatus() {
  loginValidator.cancel();
  submissionBlocked = false;
  idMismatchBlocked = false;
  loginRejectedBlocked = false;
  setWarningText('');
  loginReady();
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
    if (!currentStudent) loginValidator.schedule(0);
  }
}

function clearExamModalInert() {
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
    name: '此姓名已被人使用，如继续登录，则按照学号排序',
  };
  pendingIdentityLogin = value;
  document.getElementById('identity-warning').textContent = warnings[conflict] || warnings.name;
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

function onAnsweringScreen() {
  return !document.getElementById('exam-screen').classList.contains('hidden')
    && document.getElementById('submit-success').classList.contains('hidden');
}

function openCloseExamModal() {
  if (closeExamModal.classList.contains('hidden')) {
    document.getElementById('exam-screen').inert = true;
    document.querySelector('.titlebar').inert = true;
    closeExamModal.classList.remove('hidden');
    document.getElementById('cancel-close-exam').focus();
  }
}

function hasOtherOpenModal() {
  return [submitModal, identityModal]
    .some((modal) => !modal.classList.contains('hidden'));
}

function closeCloseExamModal() {
  closeExamModal.classList.add('hidden');
  if (!hasOtherOpenModal()) {
    document.getElementById('exam-screen').inert = false;
    document.querySelector('.titlebar').inert = false;
  }
}

function requestClose() {
  if (onAnsweringScreen()) openCloseExamModal();
  else window.examApi.exit();
}

document.addEventListener('click', (event) => {
  const closeButton = event.target.closest?.('[data-window-action="close"]');
  if (!closeButton) return;
  event.preventDefault();
  event.stopPropagation();
  requestClose();
}, true);

document.getElementById('cancel-close-exam').addEventListener('click', () => {
  closeCloseExamModal();
  if (!hasOtherOpenModal()) document.querySelector('[data-window-action="close"]')?.focus();
});
document.getElementById('confirm-close-exam').addEventListener('click', () => {
  window.examApi.exit();
});

let connectionInitialized = false;

function connectionChanged(state) {
  const wasConnected = connected;
  connected = state.connected;
  if (wasConnected === connected && connectionInitialized) return;
  connectionInitialized = true;
  if (!connected && !identityModal.classList.contains('hidden')) closeIdentityModal();
  if (!connected && currentStudent) {
    toast('服务器已离线，继续作答并等待服务端恢复连接', 'danger');
  }
  if (connected) {
    if (!currentStudent) showScreen('login-screen');
    else if (wasConnected !== connected && document.getElementById('submit-success').classList.contains('hidden')) {
      updateProgress();
      toast('服务器已恢复连接', 'success');
    }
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
  } else if (wasConnected !== connected) loginValidator.schedule(0);
  else loginReady();
}

for (const input of document.querySelectorAll('#login-form input')) {
  input.addEventListener('compositionstart', () => {
    compositionActive = true;
  });
  input.addEventListener('input', (event) => {
    if (event.isComposing || input.isComposing || compositionActive) return;
    loginFormTouched = true;
    loginValidator.schedule(500);
  });
  input.addEventListener('compositionend', () => {
    compositionActive = false;
    loginFormTouched = true;
    loginValidator.schedule(500);
  });
  input.addEventListener('blur', () => {
    compositionActive = false;
  });
}

function loginFormValue() {
  return {
    classId: cleanLoginInputValue('class-id'),
    name: cleanLoginInputValue('student-name'),
    studentId: cleanLoginInputValue('student-id').padStart(2, '0'),
  };
}

async function attemptLogin(value, confirmDuplicate = false) {
  if (submissionBlocked || submissionChecking || idMismatchBlocked || loginRejectedBlocked || !loginInputValid()) return;
  const button = document.getElementById('login-button');
  if (!button.disabled) button.disabled = true;
  setLoginErrorText('');
  try {
    if (!confirmDuplicate) {
      const check = await window.examApi.identityCheck(value);
      if (check.mismatch) {
        idMismatchBlocked = true;
        renderStudentIdMismatchError(value.studentId);
        return;
      }
      if (check.conflict) {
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
    if (message.includes('该考生已提交试卷') || message.includes('已提交本场考试，不可重考')) {
      submissionBlocked = true;
      setLoginErrorText('');
      setWarningText(formatFormErrorText('你已提交本场考试，不可重考'));
    } else if (message.includes('已登记为') && message.includes('不一致，已拒绝登录')) {
      idMismatchBlocked = true;
      renderStudentIdMismatchError(value.studentId);
    } else if (message.includes('已拒绝登录')) {
      loginRejectedBlocked = true;
      setLoginErrorText(formatFormErrorText(message), true);
    } else if (message.includes('需要确认重复考生信息') && !confirmDuplicate) {
      openIdentityModal('name', value);
    } else if (message.includes('需要确认重复考生信息')) {
      setLoginErrorText(formatFormErrorText('考生信息与他人重复，请核对班级、学号或姓名后重试，或联系监考老师处理'), true);
    } else {
      setLoginErrorText(formatFormErrorText(message), true);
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

document.addEventListener('keydown', (event) => {
  const activeModal = !submitModal.classList.contains('hidden')
    ? submitModal
    : (!identityModal.classList.contains('hidden')
      ? identityModal
      : (!closeExamModal.classList.contains('hidden') ? closeExamModal : null));
  if (!activeModal) return;
  if (event.key === 'Escape' && [submitModal, identityModal, closeExamModal].includes(activeModal)) {
    event.preventDefault();
    if (activeModal === closeExamModal) {
      closeCloseExamModal();
      if (!hasOtherOpenModal()) document.querySelector('[data-window-action="close"]')?.focus();
    } else if (activeModal === submitModal) {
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
  clearExamModalInert();
  closeSubmitModal();
  closeIdentityModal();
  currentStudent = null;
  currentPaper = null;
  submitting = false;
  loginFormTouched = false;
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
  setLoginErrorText('');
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
  setLoginErrorText('');
  showScreen(connected ? 'login-screen' : 'connect-screen');
  loadPaper();
  toast('考试进度已删除，请重新登录');
});
window.examApi.onSubmitted(() => {
  if (!currentStudent) return;
  localStorage.removeItem(answerStorageKey());
  for (const key of Object.keys(answers)) delete answers[key];
  submitting = false;
  closeSubmitModal();
  clearExamModalInert();
  closeCloseExamModal();
  document.getElementById('exam-content').classList.add('hidden');
  document.getElementById('question-navigation').classList.add('hidden');
  document.getElementById('exam-side-panel').classList.add('hidden');
  document.getElementById('submit-button').disabled = true;
  document.getElementById('submit-success').classList.remove('hidden');
  showScreen('exam-screen');
  document.getElementById('return-login').focus();
  toast('服务端已记录你的试卷提交，无需重复交卷');
});
window.examApi.onCloseRequested(() => {
  if (closeExamModal.classList.contains('hidden')) requestClose();
});
window.examApi.onConnection(connectionChanged);
window.examApi.connection().then(connectionChanged);
