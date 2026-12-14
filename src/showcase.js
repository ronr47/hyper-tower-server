// DEBT STATUS: CLEAN
// DECISION RECORD: Pure state rendering with keyboard-accessible controls decouples specimen filtering and inspection from DOM wiring.

export const HARDWARE_SPECIMENS = [
  {
    id: "ac-01",
    title: "Harmonic Ribbon Capsule",
    category: "acoustic",
    summary: "Tensioned aluminum ribbon tuned for transient clarity without high-frequency harshness.",
    chassisMassGrams: "142 g",
    responseWindow: "18 Hz - 22 kHz",
    mountStandard: "ISO-2702 Rail"
  },
  {
    id: "op-02",
    title: "Collimated Shutter Prism",
    category: "optical",
    summary: "Zero-backlash iris aperture paired with low-scatter coated flint glass.",
    chassisMassGrams: "96 g",
    responseWindow: "420 nm - 940 nm",
    mountStandard: "M34 Lock Collar"
  },
  {
    id: "ti-03",
    title: "Ovenized Pulse Divider",
    category: "timing",
    summary: "Temperature-stabilized reference clock distributing low-jitter sync edges.",
    chassisMassGrams: "118 g",
    responseWindow: "10 MHz +/- 0.05 ppm",
    mountStandard: "SMA Dual Lock"
  },
  {
    id: "ac-04",
    title: "Damped Nearfield Horn",
    category: "acoustic",
    summary: "Constant-directivity waveguide milled from solid billet to suppress cabinet resonance.",
    chassisMassGrams: "310 g",
    responseWindow: "650 Hz - 24 kHz",
    mountStandard: "4x M6 Threaded"
  }
];

function getVisibleSpecimens(activeCategory) {
  if (activeCategory === "all") {
    return HARDWARE_SPECIMENS;
  }
  return HARDWARE_SPECIMENS.filter(function matchesCategory(specimen) {
    return specimen.category === activeCategory;
  });
}

function buildSpecimenCardElement(specimen, selectedSpecimenId, onSelectSpecimen) {
  const listItem = document.createElement("li");
  const button = document.createElement("button");
  const isSelected = specimen.id === selectedSpecimenId;
  button.type = "button";
  button.className = isSelected ? "specimen-item-card is-selected-specimen" : "specimen-item-card";
  button.setAttribute("aria-pressed", String(isSelected));
  button.innerHTML = `
    <span class="specimen-category-label">${specimen.category}</span>
    <h3 class="specimen-title-text">${specimen.title}</h3>
    <p class="specimen-summary-text">${specimen.summary}</p>
  `;
  button.addEventListener("click", function handleCardClick() {
    onSelectSpecimen(specimen.id);
  });
  listItem.appendChild(button);
  return listItem;
}

function renderInspectorPanel(inspectorElement, selectedSpecimen) {
  if (!selectedSpecimen) {
    inspectorElement.innerHTML = "<p class=\"specimen-summary-text\">No module matches this filter.</p>";
    return;
  }
  inspectorElement.innerHTML = `
    <p class="eyebrow-label">INSPECTOR // ${selectedSpecimen.id.toUpperCase()}</p>
    <h3 class="specimen-title-text">${selectedSpecimen.title}</h3>
    <p class="specimen-summary-text">${selectedSpecimen.summary}</p>
    <ul class="inspector-spec-list">
      <li>MASS: ${selectedSpecimen.chassisMassGrams}</li>
      <li>ENVELOPE: ${selectedSpecimen.responseWindow}</li>
      <li>INTERFACE: ${selectedSpecimen.mountStandard}</li>
    </ul>
  `;
}

function updateFilterButtonStates(filterButtons, activeCategory) {
  filterButtons.forEach(function syncButton(buttonElement) {
    const buttonCategory = buttonElement.getAttribute("data-category-filter");
    const isActive = buttonCategory === activeCategory;
    buttonElement.classList.toggle("is-active-filter", isActive);
    buttonElement.setAttribute("aria-pressed", String(isActive));
  });
}

export function renderShowcaseState(showcaseContext) {
  const visibleSpecimens = getVisibleSpecimens(showcaseContext.activeCategory);
  const currentSelection = visibleSpecimens.find(function isSameId(item) {
    return item.id === showcaseContext.selectedId;
  }) || visibleSpecimens[0] || null;
  showcaseContext.selectedId = currentSelection ? currentSelection.id : null;

  updateFilterButtonStates(showcaseContext.filterButtons, showcaseContext.activeCategory);
  showcaseContext.listElement.replaceChildren();

  visibleSpecimens.forEach(function appendSpecimen(specimen) {
    const cardNode = buildSpecimenCardElement(specimen, showcaseContext.selectedId, function onPick(pickedId) {
      showcaseContext.selectedId = pickedId;
      renderShowcaseState(showcaseContext);
    });
    showcaseContext.listElement.appendChild(cardNode);
  });

  renderInspectorPanel(showcaseContext.inspectorElement, currentSelection);
}

export function mountSpecimenShowcase(rootDocument) {
  const listElement = rootDocument.querySelector("[data-specimen-list]");
  const inspectorElement = rootDocument.querySelector("[data-inspector-panel]");
  const filterButtons = Array.from(rootDocument.querySelectorAll("[data-category-filter]"));
  if (!listElement || !inspectorElement) {
    return;
  }
  const showcaseContext = {
    listElement,
    inspectorElement,
    filterButtons,
    activeCategory: "all",
    selectedId: HARDWARE_SPECIMENS[0].id
  };
  filterButtons.forEach(function bindFilterClick(buttonElement) {
    buttonElement.addEventListener("click", function onFilterSelect() {
      showcaseContext.activeCategory = buttonElement.getAttribute("data-category-filter") || "all";
      renderShowcaseState(showcaseContext);
    });
  });
  renderShowcaseState(showcaseContext);
}
