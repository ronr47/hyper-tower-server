// DEBT STATUS: CLEAN
// DECISION RECORD: Spring-damped requestAnimationFrame loop with reduced-motion guard delivers smooth pointer and scroll motion without layout thrashing.

export function clampNumberBetweenBounds(valueToClamp, minimumValue, maximumValue) {
  if (valueToClamp < minimumValue) {
    return minimumValue;
  }
  if (valueToClamp > maximumValue) {
    return maximumValue;
  }
  return valueToClamp;
}

export function stepSpringTowardsTarget(springState, targetValue, stiffnessValue, dampingValue) {
  const displacementError = targetValue - springState.position;
  const springAcceleration = displacementError * stiffnessValue;
  const dampingForce = springState.velocity * dampingValue;
  springState.velocity = (springState.velocity + springAcceleration) * (1 - clampNumberBetweenBounds(dampingForce, 0, 0.85));
  springState.position += springState.velocity;
  return springState.position;
}

export function createSpringState(initialPosition) {
  return {
    position: initialPosition,
    velocity: 0
  };
}

function readScrollProgressRatio() {
  const scrollDistance = window.scrollY || 0;
  const maxHeroTravel = Math.max(window.innerHeight * 0.75, 1);
  return clampNumberBetweenBounds(scrollDistance / maxHeroTravel, 0, 1);
}

function applyMotionStylesToDom(motionContext) {
  const parallaxOffsetPx = motionContext.parallaxSpring.position * -28;
  const tiltXDegrees = motionContext.tiltXSpring.position * -8;
  const tiltYDegrees = motionContext.tiltYSpring.position * 9;
  const pointerPercentX = clampNumberBetweenBounds((motionContext.pointerXSpring.position + 0.5) * 100, 0, 100);
  const pointerPercentY = clampNumberBetweenBounds((motionContext.pointerYSpring.position + 0.5) * 100, 0, 100);

  motionContext.heroTitleElement.style.setProperty("--hero-parallax-offset", `${parallaxOffsetPx.toFixed(2)}px`);
  motionContext.tactileCardElement.style.setProperty("--card-tilt-x", `${tiltXDegrees.toFixed(2)}deg`);
  motionContext.tactileCardElement.style.setProperty("--card-tilt-y", `${tiltYDegrees.toFixed(2)}deg`);
  motionContext.tactileCardElement.style.setProperty("--pointer-x-pct", `${pointerPercentX.toFixed(1)}%`);
  motionContext.tactileCardElement.style.setProperty("--pointer-y-pct", `${pointerPercentY.toFixed(1)}%`);

  if (!motionContext.velocityReadoutElement) {
    return;
  }
  const instantSpeed = Math.abs(motionContext.parallaxSpring.velocity) + Math.abs(motionContext.tiltXSpring.velocity);
  motionContext.velocityReadoutElement.textContent = `SPRING VELOCITY: ${instantSpeed.toFixed(2)}`;
}

function advanceMotionFrame(motionContext) {
  const targetParallax = readScrollProgressRatio();
  stepSpringTowardsTarget(motionContext.parallaxSpring, targetParallax, 0.09, 0.24);
  stepSpringTowardsTarget(motionContext.tiltXSpring, motionContext.targetPointerY, 0.12, 0.26);
  stepSpringTowardsTarget(motionContext.tiltYSpring, motionContext.targetPointerX, 0.12, 0.26);
  stepSpringTowardsTarget(motionContext.pointerXSpring, motionContext.targetPointerX, 0.14, 0.25);
  stepSpringTowardsTarget(motionContext.pointerYSpring, motionContext.targetPointerY, 0.14, 0.25);
  applyMotionStylesToDom(motionContext);
  window.requestAnimationFrame(motionContext.tickFrame);
}

function handlePointerMoveOverCard(motionContext, pointerEvent) {
  const cardBounds = motionContext.tactileCardElement.getBoundingClientRect();
  const normalizedX = (pointerEvent.clientX - cardBounds.left) / Math.max(cardBounds.width, 1) - 0.5;
  const normalizedY = (pointerEvent.clientY - cardBounds.top) / Math.max(cardBounds.height, 1) - 0.5;
  motionContext.targetPointerX = clampNumberBetweenBounds(normalizedX, -0.5, 0.5);
  motionContext.targetPointerY = clampNumberBetweenBounds(normalizedY, -0.5, 0.5);
}

function handlePointerLeaveCard(motionContext) {
  motionContext.targetPointerX = 0;
  motionContext.targetPointerY = 0;
}

export function startTactileMotionEngine(rootDocument) {
  const prefersReducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  if (prefersReducedMotion) {
    return;
  }
  const heroTitleElement = rootDocument.querySelector(".hero-display-title");
  const tactileCardElement = rootDocument.querySelector("[data-tactile-card]");
  if (!heroTitleElement || !tactileCardElement) {
    return;
  }
  const motionContext = {
    heroTitleElement,
    tactileCardElement,
    velocityReadoutElement: rootDocument.querySelector("[data-scroll-velocity-readout]"),
    parallaxSpring: createSpringState(0),
    tiltXSpring: createSpringState(0),
    tiltYSpring: createSpringState(0),
    pointerXSpring: createSpringState(0),
    pointerYSpring: createSpringState(0),
    targetPointerX: 0,
    targetPointerY: 0,
    tickFrame: null
  };
  motionContext.tickFrame = function runFrame() {
    advanceMotionFrame(motionContext);
  };
  tactileCardElement.addEventListener("pointermove", function onCardMove(event) {
    handlePointerMoveOverCard(motionContext, event);
  });
  tactileCardElement.addEventListener("pointerleave", function onCardLeave() {
    handlePointerLeaveCard(motionContext);
  });
  window.requestAnimationFrame(motionContext.tickFrame);
}
