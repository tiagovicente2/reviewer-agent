<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 512 512" shape-rendering="crispEdges">
  <title>Reviewer Agent</title>
  <desc>A code diff window with an approval badge, in pixels: context lines, a removed line in the highlight, an added line and checkmark badge in the main color.</desc>
  <!-- A 16 by 16 grid of 28 unit pixels. Each color is one path of rectangles,
       with a hairline stroke of its own so no seam shows between neighbors. -->
  <path fill="{{ icon_body }}" stroke="{{ icon_body }}" d="M60 88h364v308h-364z"/>
  <path fill="{{ icon_edge }}" stroke="{{ icon_edge }}" d="M60 60h364v28h-364zM32 88h28v308h-28zM424 88h28v196h-28zM60 396h252v28h-252z"/>
  <path fill="{{ icon_ink }}" stroke="{{ icon_ink }}" d="M88 116h196v28h-196zM88 284h168v28h-168z"/>
  <path fill="{{ icon_mark }}" stroke="{{ icon_mark }}" d="M88 172h28v28h-28zM144 172h224v28h-224z"/>
  <path fill="{{ icon_shadow }}" stroke="{{ icon_shadow }}" d="M312 284h140v28h-140zM284 312h28v112h-28z"/>
  <path fill="{{ icon_main }}" stroke="{{ icon_main }}" d="M88 228h28v28h-28zM144 228h224v28h-224zM340 312h112v28h-112zM312 340h168v112h-168zM340 452h112v28h-112z"/>
  <path fill="{{ icon_body }}" stroke="{{ icon_body }}" d="M424 368h28v28h-28zM340 396h28v28h-28zM396 396h28v28h-28zM368 424h28v28h-28z"/>
</svg>
