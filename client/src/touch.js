const UP = 0;
const DOWN = 1;
const LEFT = 2;
const RIGHT = 3;

const DEAD_ZONE = 10;
const REACH = 42;
const TURN_BIAS = 1.3;

export const touch = createTouch();

function createTouch() {
  const stick = document.getElementById("stick");
  const base = stick.querySelector("svg");
  const knob = stick.querySelector(".knob");
  const trigger = document.getElementById("fire");
  let center = null;
  let direction = null;
  let pressed = false;
  let tapped = false;

  function steer({ clientX, clientY }) {
    let x = clientX - center.x;
    let y = clientY - center.y;
    const distance = Math.hypot(x, y);
    if (distance > REACH) {
      const beyond = 1 - REACH / distance;
      center.x += x * beyond;
      center.y += y * beyond;
      x -= x * beyond;
      y -= y * beyond;
    }
    direction = directionOf(x, y, direction);
    show(x, y);
  }

  function show(x, y) {
    const zone = stick.getBoundingClientRect();
    base.style.left = center === null ? "" : `${center.x - zone.left}px`;
    base.style.top = center === null ? "" : `${center.y - zone.top}px`;
    knob.style.transform = `translate(${x}px, ${y}px)`;
    stick.dataset.direction = direction ?? "";
  }

  function releaseStick() {
    center = null;
    direction = null;
    show(0, 0);
  }

  function releaseTrigger() {
    pressed = false;
    trigger.classList.remove("pressed");
  }

  hold(stick, {
    start(event) {
      center = { x: event.clientX, y: event.clientY };
      steer(event);
    },
    move: steer,
    end: releaseStick,
  });
  hold(trigger, {
    start() {
      pressed = true;
      tapped = true;
      trigger.classList.add("pressed");
    },
    move() {},
    end: releaseTrigger,
  });

  return {
    direction: () => direction,

    takeFire() {
      const fire = pressed || tapped;
      tapped = false;
      return fire;
    },
  };
}

function hold(element, { start, move, end }) {
  let finger = null;

  function release() {
    if (finger !== null) {
      finger = null;
      end();
    }
  }

  element.addEventListener("pointerdown", (event) => {
    if (finger === null) {
      finger = event.pointerId;
      element.setPointerCapture(finger);
      start(event);
    }
  });
  element.addEventListener("pointermove", (event) => {
    if (event.pointerId === finger) {
      move(event);
    }
  });
  for (const name of ["pointerup", "pointercancel"]) {
    element.addEventListener(name, (event) => {
      if (event.pointerId === finger) {
        release();
      }
    });
  }
  for (const name of ["touchstart", "contextmenu"]) {
    element.addEventListener(name, (event) => event.preventDefault());
  }
  window.addEventListener("blur", release);
}

function directionOf(x, y, current) {
  if (Math.hypot(x, y) < DEAD_ZONE) {
    return null;
  }
  const isVertical = current === UP || current === DOWN;
  const bias = current === null ? 1 : isVertical ? TURN_BIAS : 1 / TURN_BIAS;
  if (Math.abs(y) * bias > Math.abs(x)) {
    return y < 0 ? UP : DOWN;
  }
  return x < 0 ? LEFT : RIGHT;
}
