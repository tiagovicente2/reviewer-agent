<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 512 512">
  <title>Reviewer Agent</title>
  <desc>A code diff window in the theme's colors: a dark review card with context, removed and added diff lines, and an approval badge at the corner, each piece with a hard shadow.</desc>
  <defs>
    <linearGradient id="main" x1="0" y1="0" x2="1" y2="1">
      <stop stop-color="{{ icon_main }}"/>
      <stop offset="1" stop-color="{{ icon_main_end }}"/>
    </linearGradient>
  </defs>
  <g transform="translate(256 256) scale(1.2) translate(-256 -256)">
    <!-- The review card; one hard shadow, as Hype's slides. -->
    <rect x="78" y="88" width="328" height="328" rx="26" fill="{{ icon_shadow }}" transform="translate(0 8)"/>
    <rect x="78" y="88" width="328" height="328" rx="26" fill="{{ icon_body }}" stroke="{{ icon_edge }}" stroke-width="3"/>
    <!-- Top context line. -->
    <rect x="116" y="134" width="184" height="22" rx="11" fill="{{ icon_ink }}"/>
    <!-- Removed line (-), in the secondary highlight. -->
    <rect x="116" y="198" width="24" height="10" rx="5" fill="{{ icon_mark }}"/>
    <rect x="154" y="188" width="210" height="30" rx="15" fill="{{ icon_mark }}"/>
    <!-- Added line (+), in the theme's accent. -->
    <rect x="116" y="258" width="24" height="10" rx="5" fill="url(#main)"/>
    <rect x="123" y="251" width="10" height="24" rx="5" fill="url(#main)"/>
    <rect x="154" y="248" width="210" height="30" rx="15" fill="url(#main)"/>
    <!-- Bottom context line, clearing the badge. -->
    <rect x="116" y="314" width="160" height="22" rx="11" fill="{{ icon_ink }}"/>
    <!-- Approval checkmark badge floating on the bottom-right corner. -->
    <circle cx="370" cy="364" r="64" fill="{{ icon_shadow }}" transform="translate(0 8)"/>
    <circle cx="370" cy="364" r="64" fill="url(#main)"/>
    <path d="M340 366L361 387L402 342" fill="none" stroke="{{ icon_body }}" stroke-width="18" stroke-linecap="round" stroke-linejoin="round"/>
  </g>
</svg>
