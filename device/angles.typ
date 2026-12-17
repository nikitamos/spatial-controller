#import "@preview/cetz:0.5.3"

#let arrmul(array, m) = array.map(x => x * m)
#let angle_vec(angle) = (calc.cos(angle * calc.pi / 180), calc.sin(angle * calc.pi / 180))

#cetz.canvas({
  import cetz.draw: *
  let inner_radius = 15.5mm
  let outer_radius = inner_radius + 3.5mm
  let da = 8.3
  for i in range(0, 360, step: 20) {
    let unit = angle_vec(i)
    line(arrmul(unit, inner_radius), arrmul(unit, outer_radius))

    content(arrmul(angle_vec(i + da), 0.5*(inner_radius+outer_radius)), angle: (i + da - 90) * 1deg, text(size: 8pt)[#i#sym.degree],)
  }
  circle((0, 0), radius: inner_radius)
  circle((0, 0), radius: outer_radius)
})
