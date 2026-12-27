# A window of the tests' own: a price, a button that adds it, and the total.
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$f = New-Object Windows.Forms.Form
$f.Text = "Shop till"
$f.ClientSize = New-Object Drawing.Size 300, 160
$price = New-Object Windows.Forms.TextBox
$price.AccessibleName = "Price"
$price.Text = "0"
$price.SetBounds(20, 20, 200, 24)
$add = New-Object Windows.Forms.Button
$add.Text = "Add"
$add.SetBounds(20, 60, 100, 30)
$sum = New-Object Windows.Forms.Label
$sum.Text = "Total 0"
$sum.SetBounds(20, 110, 200, 24)
$script:total = 0
$add.Add_Click({ $script:total += [int]$price.Text; $sum.Text = "Total $script:total" })
$f.Controls.AddRange(@($price, $add, $sum))
[Windows.Forms.Application]::Run($f)
